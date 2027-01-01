//! The pages of Docker: containers, images, volumes and networks.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use egui::{
    Align, Align2, Color32, Frame, Label, Layout, Margin, Rect, Response, RichText, Sense, Ui, UiBuilder, pos2, vec2,
};
use serde_json::Value;

use crate::app::{App, Failure, Page, Pick, Question, Shelf, View};
use crate::host::{
    self, Build, Container, Docker, Entry, Feed, Image, Inside, Machine, Order, Power, Tail, Through, Work, quote,
    read_builds, read_inside,
};
use crate::look::{
    self, GAP, Kind, ROUND, Words, area, button, button_with, card, choice, dim, field, focus, graph, icon,
    icon_button, icon_in, line, look, page, row, switch, tall_row, tile_of, title, words,
};
use crate::pages::{GRAPH, NO_LOG, figure, gigabytes, heading, log_text, points, problem, read_port, text_lines};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Show {
    All,
    Running,
    Stopped,
}

const SHOWS: [(Show, &str); 3] = [(Show::All, "全部"), (Show::Running, "執行中"), (Show::Stopped, "已停止")];
const VIEWS: [(View, &str); 4] =
    [(View::Log, "記錄"), (View::Info, "資訊"), (View::Files, "檔案"), (View::Usage, "用量")];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sort {
    Name,
    Load,
    Held,
}

/// The container that the user describes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToRun {
    pub image: String,
    pub name: String,
    pub ports: String,
    /// One in each line.
    pub variables: String,
    pub mounts: String,
    pub command: String,
    /// Whether it starts together with Docker.
    pub always: bool,
}

/// What something in a machine is about, for the name of its job. With a "+" its progress has a card of its own.
pub const NEW: &str = "+";
/// How long Docker may take after the machine is on, before we call it a problem.
pub const STARTS: Duration = Duration::from_secs(30);
const PROJECT: &str = "project:";
/// In the place of the name of a project, for the containers that Kubernetes made. Compose allows no such name.
pub const KUBERNETES: &str = "Kubernetes:";
/// What a change of the list of builds is about.
pub const BUILDS: &str = "建置記錄";

const TALL: f32 = 52.0;
/// The same for files.
const FLAT: f32 = 36.0;
const TILE: f32 = 32.0;
pub const BUTTONS: f32 = 4.0 * look::HEIGHT + 3.0 * 4.0;
const BUILT_IN: [&str; 3] = ["bridge", "host", "none"];
const EXAMPLE: &str = "docker run -d -p 8080:80 nginx";

/// Where the columns of the containers are.
struct Columns {
    /// Without it there is no room for the ports.
    ports: Option<f32>,
    /// These two are the right ends.
    load: f32,
    held: f32,
}

impl Columns {
    const PORTS: f32 = 130.0;

    fn of(rect: Rect) -> Self {
        let held = rect.right() - 12.0 - BUTTONS - 16.0;
        let load = held - 84.0;
        let ports = (rect.width() > 640.0).then_some(load - 64.0 - Self::PORTS);
        Self { ports, load, held }
    }

    fn name_ends(&self) -> f32 {
        self.ports.unwrap_or(self.load - 48.0) - 12.0
    }
}

enum Line<'a> {
    /// With all that it has, and those of them that the user is looking for.
    Project(&'a str, Vec<&'a Container>, Vec<&'a Container>),
    Container(&'a Container),
}

/// What a click on a line of a table does.
#[derive(Clone, Copy, PartialEq)]
pub enum Click {
    Nothing,
    Opens,
    /// With whether it is chosen, or nothing if only a part of it is.
    Chooses(Option<bool>),
}

/// The command line of Windows has room for some hundred ids.
pub fn for_all(what: &str, begin: &str, command: &[&str], all: &[&str]) -> Vec<Work> {
    all.chunks(100).map(|some| order(what, begin, &[command, some].concat())).collect()
}

pub fn order(what: &str, begin: &str, args: &[&str]) -> Work {
    order_with(what, begin, args, None)
}

pub fn order_with(what: &str, begin: &str, args: &[&str], file: Option<Through>) -> Work {
    let args = args.iter().map(|arg| arg.to_string()).collect();
    Work::Order(Order { what: what.into(), begin: begin.into(), args, file })
}

pub fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// A name that Windows takes for a file, with `end` behind it.
fn for_windows(name: &str, end: &str) -> String {
    let allowed = |c: char| if c.is_control() || "<>:\"/\\|?*".contains(c) { '-' } else { c };
    let name: String = name.chars().map(allowed).collect();
    format!("{}{end}", name.trim_start().trim_end_matches(['.', ' ']))
}

/// "nginx" of "docker.io/library/nginx:alpine".
pub fn short(image: &str) -> &str {
    let last = image.rsplit('/').next().unwrap_or(image);
    last.split([':', '@']).next().unwrap_or(last)
}

/// An image without a tag is the latest one.
fn with_tag(image: &str) -> String {
    if has_tag(image) { image.into() } else { format!("{image}:latest") }
}

fn has_tag(image: &str) -> bool {
    image.rsplit('/').next().is_some_and(|last| last.contains([':', '@']))
}

fn tags_of(image: &Image) -> Vec<&str> {
    image.names.iter().map(String::as_str).filter(|name| has_tag(name)).collect()
}

fn id_of(image: &Image) -> String {
    image.id.trim_start_matches("sha256:").chars().take(12).collect()
}

fn name_of(image: &Image) -> String {
    match (tags_of(image).first(), image.names.first()) {
        (Some(tag), _) => tag.to_string(),
        (None, Some(name)) => format!("{name}（{}）", id_of(image)),
        (None, None) => format!("沒有名稱（{}）", id_of(image)),
    }
}

/// How docker is told to delete or to save all of it.
fn all_of(image: &Image) -> Vec<&str> {
    let tags = tags_of(image);
    if tags.is_empty() { vec![&image.id] } else { tags }
}

/// Whether its Kubernetes has images of its own, because its nodes are containers.
fn takes_images(machine: &Machine) -> bool {
    machine.kubernetes && machine.kubernetes_nodes > 0
}

/// Whether this is a name or the beginning of the id of an image, as "docker create" sees it.
fn is_image(image: &Image, typed: &str) -> bool {
    let id = |text: &str| text.trim_start_matches("sha256:").to_string();
    image.names.contains(&with_tag(typed)) || id(&image.id).starts_with(&id(typed))
}

/// How Windows reaches a container: by its ports, or by its name if none of them leads out of the machine.
fn addresses(machine: &Machine, container: &Container) -> Vec<String> {
    let reached = |port: &u16| machine.ports.iter().find(|its| its.machine == *port && its.problem.is_empty());
    let ports = container.ports.iter().filter_map(reached).map(|port| format!("localhost:{}", port.windows));
    let named = container.ports.is_empty() && has_name(machine, container);
    ports.chain(named.then(|| container.address.clone())).collect()
}

fn has_name(machine: &Machine, container: &Container) -> bool {
    machine.names && !container.address.is_empty()
}

pub fn ago(seconds: u64) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |now| now.as_secs());
    match now.saturating_sub(seconds) / 60 {
        0 => "剛剛".into(),
        minutes @ ..60 => format!("{minutes} 分鐘前"),
        minutes @ ..1440 => format!("{} 小時前", minutes / 60),
        minutes @ ..43200 => format!("{} 天前", minutes / 1440),
        minutes @ ..525_600 => format!("{} 個月前", minutes / 43200),
        minutes => format!("{} 年前", minutes / 525_600),
    }
}

/// The seconds since 1970 of "2026-12-31T08:09:10.123Z".
pub fn read_time(text: &str) -> Option<u64> {
    let mut parts = text.split(['-', 'T', ':', '.', 'Z']).map(str::parse::<u64>);
    let mut next = || parts.next()?.ok();
    let (year, month, day, hour, minute, second) = (next()?, next()?, next()?, next()?, next()?, next()?);
    if year < 1970 || !(1..=12).contains(&month) {
        return None;
    }
    // A year that begins in March has its leap day at the end.
    let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = year * 365 + year / 4 - year / 100 + year / 400 + (month * 153 + 2) / 5 + day - 1;
    Some((days - 719_468) * 86400 + hour * 3600 + minute * 60 + second)
}

/// "C:\data:/data" for the shell of the machine, where C: is /mnt/c. The source can also be the name of a volume.
pub fn read_mount(text: &str) -> Option<String> {
    let text = text.trim();
    let drive = text.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) && text[1..].starts_with([':']);
    let begin = if drive && text[2..].starts_with(['\\', '/']) { 2 } else { 0 };
    let at = begin + text[begin..].find(":/")?;
    let (from, to) = (&text[..at], &text[at..]);
    let from = match begin {
        0 => from.to_string(),
        _ if !text.starts_with(['c', 'C']) => return None,
        _ => format!("/mnt/c{}", from[2..].replace('\\', "/")),
    };
    (!from.is_empty()).then(|| from + to)
}

/// "KEY=a b" of a line of an .env file: 'export KEY="a b" # why'.
pub fn read_variable(line: &str) -> Option<String> {
    let line = line.trim();
    let (name, value) = line.strip_prefix("export ").unwrap_or(line).split_once('=')?;
    let (name, value) = (name.trim(), value.trim());
    let quoted = value.chars().next().filter(|first| "'\"".contains(*first)).and_then(|quote| {
        let (inside, rest) = value[1..].rsplit_once(quote)?;
        (rest.is_empty() || rest.trim_start().starts_with('#')).then_some(inside)
    });
    let value = quoted.unwrap_or_else(|| value.split_once(" #").map_or(value, |(value, _)| value.trim_end()));
    (!name.is_empty() && !name.contains(char::is_whitespace)).then(|| format!("{name}={value}"))
}

/// Those that say something: "#" begins a comment.
fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// Whether a command is more than words, some of them in quotes.
fn needs_shell(command: &str) -> bool {
    let (mut quote, mut all) = (None, command.chars());
    while let Some(c) = all.next() {
        match (quote, c) {
            (Some(begin), _) if c == begin => quote = None,
            (Some('\''), _) => {}
            (_, '\\') => {
                if all.next().is_none() {
                    return true;
                }
            }
            (_, '$' | '`') => return true,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, _) if "&|;<>()*?[#~".contains(c) => return true,
            _ => {}
        }
    }
    quote.is_some()
}

impl ToRun {
    fn ports(&self) -> Option<Vec<(u16, u16)>> {
        self.ports.split([' ', ',', '，', '、']).filter(|port| !port.is_empty()).map(read_port).collect()
    }

    /// The mistake in each field, if there is one.
    fn problems(&self) -> [Option<&'static str>; 4] {
        let inside = |c: char| c.is_ascii_alphanumeric() || "_.-".contains(c);
        let name = self.name.is_empty()
            || self.name.len() > 1 && self.name.chars().all(inside) && !self.name.starts_with(['_', '.', '-']);
        let variables = lines(&self.variables).all(|line| read_variable(line).is_some());
        let mounts = lines(&self.mounts).all(|line| read_mount(line).is_some());
        [
            (!name).then_some("只能用英文、數字、「_」、「.」和「-」，至少兩個字，開頭要是英文或數字。"),
            self.ports().is_none().then_some("寫成 8080:80。有好幾個時用空白隔開。"),
            (!variables).then_some("每一行寫成 名稱=內容。"),
            (!mounts).then_some("每一行寫成 C:\\資料夾:/容器裡的路徑。Windows 的資料夾只能用 C 槽的。"),
        ]
    }

    /// The name that it gets, or what it is made of.
    pub fn known_as(&self) -> &str {
        if self.name.is_empty() { self.image.trim() } else { &self.name }
    }

    /// For the shell of the machine. A container that cannot be started does not stay, so that this can be tried again.
    pub fn command(&self) -> String {
        let mut all = vec!["docker create".to_string()];
        if !self.name.is_empty() {
            all.push(format!("--name {}", self.name));
        }
        if self.always {
            all.push("--restart unless-stopped".into());
        }
        all.extend(self.ports().into_iter().flatten().map(|(windows, to)| format!("-p {windows}:{to}")));
        all.extend(lines(&self.variables).filter_map(read_variable).map(|line| format!("-e {}", quote(&line))));
        all.extend(lines(&self.mounts).filter_map(read_mount).map(|mount| format!("-v {}", quote(&mount))));
        all.push(quote(self.image.trim()));
        let command = self.command.trim();
        all.push(if needs_shell(command) { format!("sh -c {}", quote(command)) } else { command.into() });
        let create = all.join(" ");
        format!("id=$({}) && {{ docker start $id || {{ docker rm --volumes $id; exit 1; }}; }}", create.trim_end())
    }
}

/// The space of a page that has a table or a log, which scrolls by itself.
pub fn whole<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    let margin = Margin { left: 28, right: 28, top: 20, bottom: 20 };
    Frame::new().inner_margin(margin).show(ui, content).inner
}

/// The name of a page, what is known about it, and what can be done with it. Returns whether to go back.
/// `back` says where the button at the left leads, if there is to be one.
pub fn top(ui: &mut Ui, back: &str, name: &str, about: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) -> bool {
    let size = vec2(ui.available_width(), look::HEIGHT);
    let bar = ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        right(ui);
        let rest = ui.available_size();
        let left = ui.allocate_ui_with_layout(rest, Layout::left_to_right(Align::Center), |ui| {
            let inside = !back.is_empty();
            let back = inside && icon_button(ui, icon::BACK, back).clicked();
            ui.scope(|ui| {
                let title = Label::new(RichText::new(name).heading());
                if !inside {
                    ui.add(title.extend());
                    return;
                }
                ui.set_max_width((ui.available_width() - 110.0).max(40.0));
                ui.add(title.truncate());
            });
            ui.add_space(4.0);
            about(ui);
            back
        });
        left.inner
    });
    bar.inner
}

/// At the top of a page. It leaves room for the name.
fn search_field(ui: &mut Ui, search: &mut String) {
    let wide = (ui.available_width() - 150.0).clamp(90.0, 200.0);
    field(ui, search, "搜尋名稱", wide, "搜尋");
}

pub fn count(text: String) -> impl FnOnce(&mut Ui) {
    move |ui| {
        ui.add(Label::new(RichText::new(text).color(look(ui).dim).size(look::SMALL)).truncate());
    }
}

/// A page with nothing but what to do next. Returns whether the user wants that.
pub fn invite(ui: &mut Ui, name: &str, about: &str, action: &str) -> bool {
    invite_with(ui, name, about, |ui| !action.is_empty() && button(ui, Kind::Main, action).clicked())
}

pub fn invite_with<R>(ui: &mut Ui, name: &str, about: &str, actions: impl FnOnce(&mut Ui) -> R) -> R {
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.28).max(20.0));
        ui.label(RichText::new(name).family(look::bold()).size(18.0));
        ui.add(Label::new(about).wrap());
        ui.add_space(GAP);
        actions(ui)
    })
    .inner
}

/// `draw` draws the line of that number, and before all of them what is above them.
pub fn table(ui: &mut Ui, id: &str, count: usize, draw: impl FnMut(&mut Ui, Option<usize>)) {
    table_with(ui, id, TALL, count, draw);
}

fn table_with(ui: &mut Ui, id: &str, high: f32, count: usize, mut draw: impl FnMut(&mut Ui, Option<usize>)) {
    let colors = look(ui);
    let frame = Frame::new().fill(colors.card).stroke(egui::Stroke::new(1.0_f32, colors.line)).corner_radius(10);
    frame.inner_margin(4).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        draw(ui, None);
        let area = egui::ScrollArea::vertical().id_salt(id).auto_shrink([false, true]);
        area.show_rows(ui, high, count, |ui, shown| shown.for_each(|number| draw(ui, Some(number))));
    });
}

/// The space of a line of a table.
pub fn space(ui: &mut Ui, id: &str, name: &str, click: Click) -> (Rect, Response) {
    space_of(ui, TALL, id, name, click)
}

fn space_of(ui: &mut Ui, high: f32, id: &str, name: &str, click: Click) -> (Rect, Response) {
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), high));
    let sense = if click == Click::Nothing { Sense::hover() } else { Sense::click() };
    let response = ui.interact(rect, ui.id().with(id), sense);
    if click != Click::Nothing {
        response.widget_info(|| match click {
            Click::Chooses(on) => {
                egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on == Some(true), format!("選取 {name}"))
            }
            _ => egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name),
        });
        let color = if matches!(click, Click::Chooses(on) if on != Some(false)) { Some(look(ui).chosen) } else { None };
        if let Some(color) = color.or(ui.rect_contains_pointer(rect).then_some(look(ui).hover)) {
            ui.painter().rect_filled(rect, ROUND, color);
        }
        focus(ui, &response, ROUND);
    }
    (rect, response)
}

/// The place for the buttons of a line. The first one is at the right.
pub fn buttons(ui: &mut Ui, rect: Rect, id: &str) -> Ui {
    buttons_in(ui, rect, id, BUTTONS)
}

pub fn buttons_in(ui: &mut Ui, rect: Rect, id: &str, wide: f32) -> Ui {
    let right = Rect::from_min_max(pos2(rect.right() - 12.0 - wide, rect.top()), rect.max - vec2(12.0, 0.0));
    ui.interact(right, ui.id().with((id, "buttons")), Sense::click());
    let layout = Layout::right_to_left(Align::Center);
    let mut inside = ui.new_child(UiBuilder::new().id_salt(id).max_rect(right).layout(layout));
    inside.spacing_mut().item_spacing.x = 4.0;
    inside
}

pub fn two_lines(ui: &Ui, left: f32, right: f32, y: f32, name: &str, about: &str) {
    words(ui, pos2(left, y), Align2::LEFT_BOTTOM, name, Words::Name, right - left);
    words(ui, pos2(left, y + 1.0), Align2::LEFT_TOP, about, Words::Small, right - left);
}

pub fn tile_at(rect: Rect, left: f32) -> Rect {
    Rect::from_min_size(pos2(left, rect.center().y - TILE / 2.0), vec2(TILE, TILE))
}

/// In the corner of its tile, on what a line has behind it.
pub fn state_dot(ui: &Ui, rect: Rect, tile: Rect, color: Option<Color32>) {
    let colors = look(ui);
    let corner = tile.right_bottom() - vec2(3.0, 3.0);
    let behind = if ui.rect_contains_pointer(rect) { colors.hover } else { colors.card };
    ui.painter().circle_filled(corner, 7.0, behind);
    look::dot(ui, corner, color);
}

/// A line of a table that is not about containers. Returns the place for its buttons, if there are to be any.
fn thing(
    app: &mut App,
    ui: &mut Ui,
    id: &str,
    can: bool,
    picture: Result<&str, &str>,
    words_of: [&str; 3],
) -> Option<Ui> {
    let [name, about, size] = words_of;
    let click = app.click_of(ui, &[id], can, Click::Nothing);
    let (rect, response) = space(ui, id, name, click);
    let tile = tile_at(rect, rect.left() + 12.0);
    match (click, picture) {
        (Click::Chooses(on), _) => look::check(ui, tile, on),
        (_, Ok(kind)) => tile_of(ui, tile, kind),
        (_, Err(icon)) => plain_tile(ui, tile, icon),
    }
    let ends = rect.right() - 12.0 - BUTTONS - 16.0;
    words(ui, pos2(ends, rect.center().y), Align2::RIGHT_CENTER, size, Words::Plain, 90.0);
    two_lines(ui, tile.right() + 12.0, ends - 100.0, rect.center().y, name, about);
    if response.clicked() {
        app.choose(&[id]);
    }
    (app.chosen.is_none() && click == Click::Nothing).then(|| buttons(ui, rect, id))
}

pub fn plain_tile(ui: &Ui, rect: Rect, icon: &str) {
    let colors = look(ui);
    ui.painter().rect_filled(rect, 7.0, colors.chosen);
    icon_in(ui, rect, icon, 15.0, colors.accent);
}

/// "a, b and 3 more" of the things that something is about to happen to.
fn some(names: &[&str]) -> String {
    const SHOWN: usize = 5;
    let first = names.iter().take(SHOWN).map(|name| shortened(name)).collect::<Vec<_>>().join("、");
    if names.len() > SHOWN { format!("{first}等 {} 個", names.len()) } else { first }
}

/// What uses something, in a few words.
fn users(all: &[&Container]) -> String {
    match all {
        [] => "沒有容器在用".into(),
        [one] => format!("{} 在用", one.known_as()),
        [first, rest @ ..] => format!("{} 和另外 {} 個在用", first.known_as(), rest.len()),
    }
}

/// Names and what they are, in a card.
fn facts(ui: &mut Ui, about: &str, all: &[(String, String)]) {
    const NAME: f32 = 150.0;
    if all.is_empty() {
        return;
    }
    title(ui, about);
    card(ui, |ui| {
        for (name, value) in all {
            ui.horizontal_top(|ui| {
                if !name.is_empty() {
                    ui.allocate_ui_with_layout(vec2(NAME, 20.0), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(NAME);
                        dim(ui, name);
                    });
                }
                ui.add(Label::new(value).selectable(true).wrap());
            });
        }
    });
}

impl App {
    pub fn docker_page(&mut self, ui: &mut Ui, shelf: Shelf) {
        let Some((machine, docker)) = self.ready(ui, shelf.name()) else { return };
        whole(ui, |ui| match shelf {
            Shelf::Containers => self.containers(ui, &machine, &docker),
            Shelf::Images => self.images(ui, &machine, &docker),
            Shelf::Volumes => self.volumes(ui, &machine, &docker),
            Shelf::Networks => self.networks(ui, &machine, &docker),
            Shelf::Builds => self.builds(ui, &machine),
        });
    }

    /// Docker, if it can be shown. If not, the page says what to do.
    fn ready(&mut self, ui: &mut Ui, name: &str) -> Option<(Machine, Arc<Docker>)> {
        let machine = self.docker_machine().cloned();
        let docker = self.docker();
        if let Some(machine) = &machine
            && machine.docker
            && let Some(docker) = docker.clone().filter(|docker| docker.on)
        {
            return Some((machine.clone(), docker));
        }
        whole(ui, |ui| {
            top(
                ui,
                "",
                name,
                |_| {},
                |ui| {
                    if let Some(machine) = &machine {
                        self.switch_docker(ui, machine);
                    }
                },
            );
            let Some(machine) = machine else {
                if invite(ui, "還沒有虛擬機", "Docker 要裝在虛擬機裡。", "新增虛擬機") {
                    self.page = Page::New;
                }
                return;
            };
            let name = &machine.name;
            self.news(ui, name);
            if self.jobs.contains_key(name) {
                return;
            }
            if !machine.docker {
                let all = self.machines.iter().flatten();
                let all: Vec<_> = all.map(|its| its.name.clone()).collect();
                if all.len() > 1 {
                    let mut chosen = all.iter().position(|its| its == name).unwrap_or(0);
                    let names: Vec<_> = all.iter().enumerate().map(|(number, name)| (number, name.as_str())).collect();
                    if choice(ui, &names, &mut chosen) {
                        self.docker_of = Some(all[chosen].clone());
                    }
                }
                let (title, about) = match machine.docker_installed {
                    true => (
                        format!("{name} 的 Docker 已停用"),
                        "它還裝在這台裡面，不用再下載。原本的容器、映像檔和資料都還在。",
                    ),
                    false => (
                        format!("在 {name} 啟用 Docker"),
                        "第一次會下載約 110 MB，裝在這台裡面。之後在這裡管理容器，在它的終端機裡用 docker 指令。",
                    ),
                };
                if invite(ui, &title, about, "啟用 Docker") {
                    self.start(name, Work::Docker(true));
                }
                return;
            }
            match (machine.power, docker) {
                (Power::Off, _) => {
                    let about = "開機後 Docker 會自己啟動。";
                    if invite(ui, &format!("{name} 沒有開機"), about, "開機") {
                        self.start(name, Work::Start);
                    }
                }
                (Power::Starting, _) => {
                    invite(ui, "正在開機…", "", "");
                }
                (Power::Full, _) => {
                    invite(ui, &format!("{name} 暫停中"), "C 槽滿了。清出空間後會自己繼續。", "");
                }
                (Power::On, None) => {
                    invite(ui, "正在讀取…", "", "");
                }
                (Power::On, Some(_)) if self.docker.as_ref().is_some_and(|(_, feed)| feed.quiet() < STARTS) => {
                    invite(ui, "正在等 Docker 啟動…", "", "");
                }
                (Power::On, Some(_)) => {
                    let job = format!("{name}/{NEW}docker");
                    self.news(ui, &job);
                    let about = "可以重新啟動它。容器會先停止，設定成隨 Docker 啟動的會再啟動。";
                    if !self.jobs.contains_key(&job) && invite(ui, "Docker 沒有回應", about, "重新啟動 Docker")
                    {
                        let restart = if machine.system == "alpine" {
                            "sudo rc-service docker restart"
                        } else {
                            "sudo systemctl restart docker.socket docker.service"
                        };
                        self.start(&job, order("Docker", "正在重新啟動 Docker…", &[restart]));
                    }
                }
            }
        });
        None
    }

    /// At the top of each page about what Docker has.
    fn switch_docker(&mut self, ui: &mut Ui, machine: &Machine) {
        let name = &machine.name;
        let job = self.jobs.get(name);
        let begun = job.into_iter().flat_map(|job| &job.all).find_map(|work| match work {
            Work::Docker(on) => Some(*on),
            _ => None,
        });
        let on = begun.unwrap_or(machine.docker);
        ui.add_enabled_ui(job.is_none(), |ui| {
            let what = if on { "停用" } else { "啟用" };
            let switch = look::main_switch(ui, on, "Docker", &format!("{name} 的 Docker"));
            if !switch.on_hover_text(format!("{what} {name} 的 Docker")).clicked() {
                return;
            }
            if on {
                self.question = Some(ask_to_stop(machine));
            } else {
                self.start(name, Work::Docker(true));
            }
        });
    }

    /// What is being done with a machine and what is in it.
    pub fn all_news(&mut self, ui: &mut Ui, machine: &str) {
        self.news(ui, machine);
        let (about, own) = (format!("{machine}/"), format!("{machine}/{NEW}"));
        let jobs = self.jobs.keys().filter(|job| job.starts_with(&own));
        let failures = self.failures.keys().filter(|job| job.starts_with(&about));
        let mut all: Vec<String> = jobs.chain(failures).cloned().collect();
        all.sort();
        all.dedup();
        all.iter().for_each(|job| self.news(ui, job));
    }

    /// Asks before it deletes all these with `command`, which begins with what Docker calls them, and does `rest`.
    fn delete_all(
        &mut self,
        machine: &str,
        heading: String,
        text: String,
        command: &[&str],
        all: &[&str],
        rest: Option<Work>,
    ) {
        let job = self.new_job(machine, command[0]);
        let work =
            for_all("刪除", "正在刪除…", &[&["docker"], command].concat(), all).into_iter().chain(rest).collect();
        self.question = Some(Question::Sure { heading, text, yes: "刪除", job, work });
    }

    /// A click chooses while the user is choosing, and with Ctrl it begins that. `ids` is one line of the table.
    fn click_of(&self, ui: &Ui, ids: &[&str], can: bool, otherwise: Click) -> Click {
        let begins = can && ui.input(|input| input.modifiers.command);
        match &self.chosen {
            Some(_) if !can => Click::Nothing,
            Some(chosen) => match ids.iter().filter(|id| chosen.contains(**id)).count() {
                0 => Click::Chooses(Some(false)),
                some => Click::Chooses((some == ids.len()).then_some(true)),
            },
            None if begins => Click::Chooses(Some(false)),
            None => otherwise,
        }
    }

    fn choose(&mut self, ids: &[&str]) {
        let chosen = self.chosen.get_or_insert_default();
        if ids.iter().all(|id| chosen.contains(*id)) {
            chosen.retain(|id| !ids.contains(&id.as_str()));
        } else {
            chosen.extend(ids.iter().map(|id| id.to_string()));
        }
    }

    /// The button that begins it, for a page where something can be chosen.
    fn choose_button(&mut self, ui: &mut Ui, can: bool) {
        ui.add_enabled_ui(can, |ui| {
            if button(ui, Kind::Plain, "選取").on_hover_text("按住 Ctrl 點一列也可以").clicked() {
                self.chosen = Some(BTreeSet::new());
            }
        });
    }

    /// The top of a page while the user is choosing among `all`. `right` has what can be done with those that are chosen.
    fn top_of_chosen<'a>(&mut self, ui: &mut Ui, all: &[&'a str], right: impl FnOnce(&mut Self, &mut Ui, &[&'a str])) {
        let Some(chosen) = &mut self.chosen else { return };
        chosen.retain(|id| all.contains(&id.as_str()));
        let now: Vec<_> = all.iter().copied().filter(|id| chosen.contains(*id)).collect();
        let about = if now.is_empty() { "點要選的" } else { "" };
        let done = ui.input(|input| input.key_pressed(egui::Key::Escape)) && self.question.is_none();
        top(ui, "", &format!("選了 {} 個", now.len()), count(about.into()), |ui| {
            let done = button(ui, Kind::Plain, "完成").clicked() || done;
            ui.add_enabled_ui(!now.is_empty(), |ui| right(self, ui, &now));
            let every = now.len() == all.len();
            if button(ui, Kind::Plain, if every { "全部不選" } else { "全選" }).clicked()
                && let Some(chosen) = &mut self.chosen
            {
                *chosen = if every { BTreeSet::new() } else { all.iter().map(|id| id.to_string()).collect() };
            }
            if done {
                self.chosen = None;
            }
        });
    }

    /// Whether something is being done with a container, or with its project.
    fn is_busy(&self, machine: &str, container: &Container) -> bool {
        let project = format!("{machine}/{PROJECT}{}", container.project);
        self.jobs.contains_key(&format!("{machine}/{}", container.id)) || self.jobs.contains_key(&project)
    }

    /// In a few words, and the colour of its dot. Without a colour it is off.
    fn state_of(&self, machine: &str, container: &Container, look: &look::Look) -> (String, Option<Color32>) {
        // What "docker stop" and "docker kill" lead to.
        const STOPPED: [u32; 3] = [0, 137, 143];
        if let Some(job) = self.jobs.get(&format!("{machine}/{}", container.id)) {
            return (job.text.trim_end_matches('…').into(), Some(look.accent));
        }
        match (container.state.as_str(), container.exit) {
            ("running", _) => ("執行中".into(), Some(look.good)),
            ("paused", _) => ("暫停中".into(), Some(look.warn)),
            ("restarting", _) => ("一直重新啟動".into(), Some(look.warn)),
            ("removing", _) => ("正在刪除".into(), Some(look.accent)),
            ("created", _) => ("還沒啟動".into(), None),
            (_, exit) if STOPPED.contains(&exit) => ("已停止".into(), None),
            (_, exit) => (format!("已停止，結束代碼 {exit}"), Some(look.bad)),
        }
    }

    fn containers(&mut self, ui: &mut Ui, machine: &Machine, docker: &Docker) {
        let all = &docker.containers;
        if self.chosen.is_some() {
            self.top_of_chosen_containers(ui, &machine.name, all);
        } else {
            let own: Vec<_> = all.iter().filter(|its| its.is_own()).collect();
            self.top_of_containers(ui, machine, &own);
        }
        self.all_news(ui, &machine.name);
        if all.is_empty() {
            self.no_containers(ui);
            return;
        }
        ui.horizontal(|ui| {
            choice(ui, &SHOWS, &mut self.show);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                field(ui, &mut self.search, "搜尋名稱或映像檔", 220.0, "搜尋");
            });
        });
        let lines = self.lines(all);
        if lines.is_empty() {
            dim(ui, "沒有符合的容器。");
            return;
        }
        table(ui, "containers", lines.len(), |ui, number| match number.map(|number| &lines[number]) {
            None => self.head_of_containers(ui),
            Some(Line::Project(name, its, found)) => self.project_line(ui, machine, name, its, found),
            Some(Line::Container(its)) => self.container_line(ui, machine, its),
        });
    }

    fn top_of_chosen_containers(&mut self, ui: &mut Ui, machine: &str, all: &[Container]) {
        let found = self.lines(all).into_iter().flat_map(|line| match line {
            Line::Project(KUBERNETES, ..) => Vec::new(),
            Line::Project(name, _, found) if self.closed.contains(name) && self.search.trim().is_empty() => found,
            Line::Project(..) => Vec::new(),
            Line::Container(its) if !its.is_own() => Vec::new(),
            Line::Container(its) => vec![its],
        });
        let found: Vec<_> = found.map(|its| its.id.as_str()).collect();
        self.top_of_chosen(ui, &found, |app, ui, ids| {
            let its: Vec<_> = all.iter().filter(|its| ids.contains(&its.id.as_str())).collect();
            let (runs, stopped): (Vec<&Container>, Vec<_>) = its.iter().partition(|its| its.runs());
            if button(ui, Kind::Danger, "刪除…").clicked() {
                let first = if runs.is_empty() {
                    String::new()
                } else {
                    format!("{} 個還在執行，會直接停掉。", runs.len())
                };
                let names: Vec<_> = its.iter().map(|its| its.name.as_str()).collect();
                let text = format!("會刪除 {}。{first}沒有放在 Volume 或資料夾裡的檔案會一起刪掉。", some(&names));
                let heading = format!("要刪除這 {} 個容器嗎？", its.len());
                app.delete_all(machine, heading, text, &["container", "rm", "--force"], ids, None);
            }
            for (text, begin, what, its) in [("停止", "正在停止", "stop", runs), ("啟動", "正在啟動", "start", stopped)]
            {
                ui.add_enabled_ui(!its.is_empty(), |ui| {
                    if button(ui, Kind::Plain, text).clicked() {
                        let ids: Vec<_> = its.iter().map(|its| its.id.as_str()).collect();
                        let begin = format!("{begin} {} 個容器…", ids.len());
                        let job = app.new_job(machine, "container");
                        app.start_all(&job, for_all("容器", &begin, &["docker", what], &ids));
                        app.chosen = None;
                    }
                });
            }
        });
    }

    fn top_of_containers(&mut self, ui: &mut Ui, machine: &Machine, all: &[&Container]) {
        let running = all.iter().filter(|its| its.runs()).count();
        let about =
            if all.is_empty() { String::new() } else { format!("{running} 個執行中，共 {} 個", all.len()) };
        top(ui, "", "容器", count(about), |ui| {
            self.switch_docker(ui, machine);
            if button_with(ui, Kind::Main, icon::ADD, "新增容器").clicked() {
                self.to_run = ToRun::default();
                self.page = Page::Run;
            }
            let stopped: Vec<_> = all.iter().filter(|its| !its.runs()).collect();
            ui.add_enabled_ui(!stopped.is_empty(), |ui| {
                if button(ui, Kind::Plain, "清理…").clicked() {
                    let names: Vec<_> = stopped.iter().map(|its| its.name.as_str()).collect();
                    let text = format!("會刪除 {}。沒有放在 Volume 或資料夾裡的檔案會一起刪掉。", some(&names));
                    let ids: Vec<_> = stopped.iter().map(|its| its.id.as_str()).collect();
                    let heading = "要刪除已經停止的容器嗎？".into();
                    self.delete_all(&machine.name, heading, text, &["container", "rm"], &ids, None);
                }
            });
            self.choose_button(ui, !all.is_empty());
        });
    }

    fn no_containers(&mut self, ui: &mut Ui) {
        if invite(ui, "還沒有容器", "在這裡新增一個，或是打開新的終端機，在裡面打：", "") {
            return;
        }
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(EXAMPLE).monospace());
            ui.add_space(GAP);
            self.copy_button(ui, EXAMPLE);
        });
    }

    /// What the table shows: first the projects, each with its containers, then the others.
    fn lines<'a>(&self, all: &'a [Container]) -> Vec<Line<'a>> {
        let search = self.search.trim().to_lowercase();
        let has = |text: &str| text.to_lowercase().contains(&search);
        let wanted = |its: &&Container| {
            (self.show == Show::All || its.runs() == (self.show == Show::Running))
                && (search.is_empty() || has(its.known_as()) || has(&its.image) || has(&its.project))
        };
        let (sort, down) = self.sort;
        let amount = |its: &[&Container]| match sort {
            Sort::Name => 0,
            Sort::Load => its.iter().map(|its| its.load).sum::<u32>(),
            Sort::Held => its.iter().map(|its| its.held).sum(),
        };
        let place = |a: (&[&Container], &str), b: (&[&Container], &str)| {
            let order = amount(a.0).cmp(&amount(b.0));
            let order = if sort == Sort::Name { a.1.cmp(b.1) } else { order };
            // Those that are the same stay in the order of their names.
            if down { order.reverse() } else { order }.then(a.1.cmp(b.1))
        };
        let mut projects = BTreeMap::<&str, Vec<&Container>>::new();
        let of = |its: &'a Container| if its.is_own() { its.project.as_str() } else { KUBERNETES };
        all.iter().for_each(|its| projects.entry(of(its)).or_default().push(its));
        projects.values_mut().for_each(|its| its.sort_by(|a, b| place((&[*a], a.known_as()), (&[*b], b.known_as()))));
        let alone = projects.remove("").unwrap_or_default();
        let of_kubernetes = projects.remove(KUBERNETES);
        let mut projects: Vec<_> = projects.into_iter().collect();
        projects.sort_by(|a, b| place((&a.1, a.0), (&b.1, b.0)));

        let group = |(name, its): (&'a str, Vec<&'a Container>)| {
            let open = !search.is_empty() || !self.closed.contains(name);
            let inside: Vec<_> = its.iter().copied().filter(wanted).collect();
            let head = (!inside.is_empty()).then(|| Line::Project(name, its, inside.clone()));
            head.into_iter().chain(inside.into_iter().filter(move |_| open).map(Line::Container)).collect::<Vec<_>>()
        };
        let mut lines: Vec<_> = projects.into_iter().flat_map(group).collect();
        lines.extend(alone.into_iter().filter(wanted).map(Line::Container));
        lines.extend(of_kubernetes.map(|its| (KUBERNETES, its)).into_iter().flat_map(group));
        lines
    }

    fn head_of_containers(&mut self, ui: &mut Ui) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
        let columns = Columns::of(rect);
        let mut column = |sort: Sort, name: &str, x: f32, right: bool| {
            let wide = 60.0;
            let left = if right { x - wide } else { x };
            let place = Rect::from_min_size(pos2(left, rect.top()), vec2(wide, rect.height()));
            let response = ui.interact(place, ui.id().with(name), Sense::click());
            let label = format!("用{name}排序");
            response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
            focus(ui, &response, ROUND);
            let align = if right { Align2::RIGHT_CENTER } else { Align2::LEFT_CENTER };
            let hot = response.hovered() || self.sort.0 == sort;
            let how = if hot { Words::SmallHot } else { Words::Small };
            words(ui, pos2(x, rect.center().y), align, name, how, wide);
            if self.sort.0 == sort {
                let arrow = if right { x + 7.0 } else { x + 34.0 };
                let place = Rect::from_center_size(pos2(arrow, rect.center().y), vec2(10.0, 10.0));
                icon_in(ui, place, if self.sort.1 { icon::DOWN } else { icon::UP }, 8.0, look(ui).dim);
            }
            if response.clicked() {
                self.sort = if self.sort.0 == sort { (sort, !self.sort.1) } else { (sort, sort != Sort::Name) };
            }
        };
        column(Sort::Name, "名稱", rect.left() + 12.0, false);
        column(Sort::Load, "CPU", columns.load, true);
        column(Sort::Held, "記憶體", columns.held, true);
        if let Some(ports) = columns.ports {
            words(ui, pos2(ports, rect.center().y), Align2::LEFT_CENTER, "連接埠", Words::Small, Columns::PORTS);
        }
    }

    fn usage(ui: &Ui, rect: Rect, columns: &Columns, load: u32, held: u32) {
        let y = rect.center().y;
        words(ui, pos2(columns.load, y), Align2::RIGHT_CENTER, &format!("{load}%"), Words::Plain, 60.0);
        words(ui, pos2(columns.held, y), Align2::RIGHT_CENTER, &gigabytes(held), Words::Plain, 76.0);
    }

    fn project_line(&mut self, ui: &mut Ui, machine: &Machine, name: &str, its: &[&Container], found: &[&Container]) {
        let id = format!("{PROJECT}{name}");
        let ids: Vec<_> = found.iter().map(|its| its.id.as_str()).collect();
        let of_kubernetes = name == KUBERNETES;
        let shown = if of_kubernetes { "Kubernetes 的容器" } else { name };
        let click = self.click_of(ui, &ids, !of_kubernetes, Click::Opens);
        let (rect, response) = space(ui, &id, shown, click);
        let columns = Columns::of(rect);
        let open = !self.search.trim().is_empty() || !self.closed.contains(name);
        let arrow = Rect::from_center_size(pos2(rect.left() + 18.0, rect.center().y), vec2(12.0, 12.0));
        icon_in(ui, arrow, if open { icon::DOWN } else { icon::RIGHT }, 10.0, look(ui).dim);
        let tile = tile_at(rect, rect.left() + 32.0);
        match click {
            Click::Chooses(on) => look::check(ui, tile, on),
            _ => plain_tile(ui, tile, if of_kubernetes { icon::KUBERNETES } else { icon::PROJECT }),
        }
        let running = its.iter().filter(|its| its.runs()).count();
        let about = match self.jobs.get(&format!("{}/{id}", machine.name)) {
            Some(job) => job.text.trim_end_matches('…').to_string(),
            None if of_kubernetes => format!("{running} 個執行中，由它自己啟動和停止"),
            None => format!("Compose · {running} 個執行中，共 {} 個", its.len()),
        };
        two_lines(ui, tile.right() + 12.0, columns.name_ends(), rect.center().y, shown, &about);
        if running > 0 {
            let sum = |value: fn(&Container) -> u32| its.iter().map(|its| value(its)).sum();
            Self::usage(ui, rect, &columns, sum(|its| its.load), sum(|its| its.held));
        }
        if click != Click::Opens {
            if response.clicked() {
                self.choose(&ids);
            }
            return;
        }
        if !of_kubernetes {
            let mut right = buttons(ui, rect, &id);
            self.project_buttons(&mut right, machine, name, its);
            if icon_button(&mut right, icon::LOG, &format!("看 {name} 的記錄")).clicked() {
                self.open(Page::Project(name.into()));
            }
        }
        if response.clicked() && !self.closed.remove(name) {
            self.closed.insert(name.into());
        }
    }

    /// What can be done with all containers of a project.
    fn project_buttons(&mut self, ui: &mut Ui, machine: &Machine, name: &str, its: &[&Container]) {
        let job = format!("{}/{PROJECT}{name}", machine.name);
        let compose = |begin, what: &[&str]| {
            order(name, begin, &[&["docker", "compose", "--progress", "quiet", "--project-name", name], what].concat())
        };
        let running: Vec<_> = its.iter().filter(|its| its.runs()).map(|its| &*its.id).collect();
        let stop = match running[..] {
            [] => vec![],
            _ => {
                let rest = order(name, "正在停止…", &[&["docker", "stop"], &running[..]].concat());
                vec![compose("正在停止…", &["stop"]), rest]
            }
        };
        ui.add_enabled_ui(!self.jobs.contains_key(&job), |ui| {
            let more = icon_button(ui, icon::MORE, &format!("更多 {name}"));
            egui::Popup::menu(&more).show(|ui| {
                ui.set_min_width(180.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                if button_with(ui, Kind::Quiet, icon::RESTART, "重新啟動").clicked() {
                    self.start(&job, compose("正在重新啟動…", &["restart"]));
                    ui.close();
                }
                if button_with(ui, Kind::Quiet, icon::COPY, "複製名稱").clicked() {
                    ui.copy_text(name.into());
                    ui.close();
                }
            });
            if icon_button(ui, icon::DELETE, &format!("刪除 {name}…")).clicked() {
                self.question = Some(Question::Sure {
                    heading: format!("要刪除 {name} 嗎？"),
                    text: format!("會停止並刪除它的 {} 個容器和網路。Volume 會留著。", its.len()),
                    yes: "刪除",
                    job: job.clone(),
                    work: [&stop[..], &[compose("正在刪除…", &["down", "--remove-orphans"])]].concat(),
                });
            }
            if !stop.is_empty() {
                if icon_button(ui, icon::STOP, &format!("停止 {name}")).clicked() {
                    self.start_all(&job, stop);
                }
            } else if icon_button(ui, icon::START, &format!("啟動 {name}")).clicked() {
                self.start(&job, compose("正在啟動…", &["start"]));
            }
        });
    }

    fn container_line(&mut self, ui: &mut Ui, machine: &Machine, its: &Container) {
        let own = its.is_own();
        let click = self.click_of(ui, &[&its.id], own, Click::Opens);
        let (rect, response) = space(ui, &its.id, its.known_as(), click);
        let (colors, columns) = (look(ui), Columns::of(rect));
        let inset = if its.project.is_empty() && own { 12.0 } else { 32.0 };
        let tile = tile_at(rect, rect.left() + inset);
        let (state, color) = self.state_of(&machine.name, its, colors);
        if let Click::Chooses(on) = click {
            look::check(ui, tile, on);
        } else {
            tile_of(ui, tile, short(&its.image));
            state_dot(ui, rect, tile, color);
        }
        let about = format!("{state} · {}", its.image);
        two_lines(ui, tile.right() + 12.0, columns.name_ends(), rect.center().y, its.known_as(), &about);
        let addresses = addresses(machine, its);
        if let Some(ports) = columns.ports {
            let y = rect.center().y;
            match &addresses[..] {
                [] => {}
                [one] => words(ui, pos2(ports, y), Align2::LEFT_CENTER, one, Words::Plain, Columns::PORTS),
                [first, rest @ ..] => {
                    let more = format!("還有 {} 個", rest.len());
                    words(ui, pos2(ports, y), Align2::LEFT_BOTTOM, first, Words::Plain, Columns::PORTS);
                    words(ui, pos2(ports, y + 1.0), Align2::LEFT_TOP, &more, Words::Small, Columns::PORTS);
                }
            }
        }
        if its.runs() {
            Self::usage(ui, rect, &columns, its.load, its.held);
        }
        if click != Click::Opens {
            if response.clicked() {
                self.choose(&[&its.id]);
            }
            return;
        }
        let mut right = buttons(ui, rect, &its.id);
        self.container_menu(&mut right, machine, its, true);
        let ui = &mut right;
        ui.add_enabled_ui(!self.is_busy(&machine.name, its), |ui| {
            if !own {
                return;
            }
            if icon_button(ui, icon::DELETE, &format!("刪除 {}…", its.name)).clicked() {
                self.ask_all_of(&machine.name, its);
            }
            let (icon, text) = if its.runs() { (icon::STOP, "停止") } else { (icon::START, "啟動") };
            if icon_button(ui, icon, &format!("{text} {}", its.name)).clicked() {
                self.switch_container(&machine.name, its);
            }
        });
        if its.runs()
            && let Some(address) = addresses.first()
            && icon_button(ui, icon::WEB, &format!("用瀏覽器開啟 {address}")).clicked()
        {
            host::open(&format!("http://{address}"));
        }
        if response.clicked() {
            self.view = View::Log;
            self.open(Page::Container(its.id.clone()));
        }
    }

    pub fn open(&mut self, page: Page) {
        self.search_log.clear();
        self.path = "/".into();
        self.page = page;
    }

    fn switch_container(&mut self, machine: &str, its: &Container) {
        let (begin, what) = if its.runs() { ("正在停止…", "stop") } else { ("正在啟動…", "start") };
        self.start(&format!("{machine}/{}", its.id), order(&its.name, begin, &["docker", what, &its.id]));
    }

    fn ask_all_of(&mut self, machine: &str, its: &Container) {
        let first = if its.runs() { "它還在執行，會直接停掉。" } else { "" };
        self.question = Some(Question::Sure {
            heading: format!("要刪除 {} 嗎？", its.name),
            text: format!("{first}沒有放在 Volume 或資料夾裡的檔案會一起刪掉。"),
            yes: "刪除",
            job: format!("{machine}/{}", its.id),
            work: vec![order(&its.name, "正在刪除…", &["docker", "rm", "--force", &its.id])],
        });
    }

    /// What is wanted less often. `shell` is whether that is in here too.
    fn container_menu(&mut self, ui: &mut Ui, machine: &Machine, its: &Container, shell: bool) {
        let job = format!("{}/{}", machine.name, its.id);
        let (own, busy) = (its.is_own(), self.is_busy(&machine.name, its));
        let more = icon_button(ui, icon::MORE, &format!("更多 {}", its.known_as()));
        egui::Popup::menu(&more).show(|ui| {
            ui.set_min_width(180.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            if shell {
                ui.add_enabled_ui(its.state == "running", |ui| {
                    if button_with(ui, Kind::Quiet, icon::SHELL, "開啟終端機").clicked() {
                        self.open_shell(machine, its);
                        ui.close();
                    }
                });
            }
            ui.add_enabled_ui(!busy, |ui| {
                if own && button_with(ui, Kind::Quiet, icon::RESTART, "重新啟動").clicked() {
                    self.start(&job, order(&its.name, "正在重新啟動…", &["docker", "restart", &its.id]));
                    ui.close();
                }
            });
            if has_name(machine, its)
                && button_with(ui, Kind::Quiet, icon::WEB, &format!("打開 {}", its.address)).clicked()
            {
                host::open(&format!("http://{}", its.address));
                ui.close();
            }
            if button_with(ui, Kind::Quiet, icon::COPY, "複製名稱").clicked() {
                ui.copy_text(its.name.clone());
                ui.close();
            }
            if !shell && own {
                ui.add_enabled_ui(!busy, |ui| {
                    if button_with(ui, Kind::Quiet, icon::DELETE, "刪除…").clicked() {
                        self.ask_all_of(&machine.name, its);
                        ui.close();
                    }
                });
            }
        });
    }

    fn open_shell(&mut self, machine: &Machine, its: &Container) {
        let command = format!("docker exec -it {}", its.id);
        self.open_shell_in(&machine.name, &its.id, its.known_as(), &command);
    }

    pub fn open_shell_in(&mut self, machine: &str, id: &str, name: &str, command: &str) {
        if let Err(why) = host::open_shell(&self.host.program, machine, Some((name, command))) {
            let failure = Failure { text: format!("沒辦法開啟終端機：{why}"), ..Failure::default() };
            self.failures.insert(format!("{machine}/{id}"), failure);
        }
    }

    pub fn container_page(&mut self, ui: &mut Ui, id: &str) {
        let Some((machine, docker)) = self.ready(ui, Shelf::Containers.name()) else { return };
        let Some(its) = docker.containers.iter().find(|its| its.id == id) else { return };
        whole(ui, |ui| {
            let (state, color) = self.state_of(&machine.name, its, look(ui));
            let back = top(
                ui,
                "回到容器",
                its.known_as(),
                |ui| look::chip(ui, &state, color),
                |ui| {
                    self.container_menu(ui, &machine, its, false);
                    ui.add_enabled_ui(!self.is_busy(&machine.name, its), |ui| {
                        if !its.is_own() {
                            return;
                        }
                        let (kind, icon, text) = match its.runs() {
                            true => (Kind::Plain, icon::STOP, "停止"),
                            false => (Kind::Main, icon::START, "啟動"),
                        };
                        if button_with(ui, kind, icon, text).clicked() {
                            self.switch_container(&machine.name, its);
                        }
                    });
                    if its.state == "running" && button_with(ui, Kind::Main, icon::SHELL, "開啟終端機").clicked() {
                        self.open_shell(&machine, its);
                    }
                    let Some(address) = addresses(&machine, its).into_iter().next().filter(|_| its.runs()) else {
                        return;
                    };
                    let open = if ui.available_width() > 420.0 {
                        button_with(ui, Kind::Plain, icon::WEB, &address)
                    } else {
                        icon_button(ui, icon::WEB, &format!("用瀏覽器開啟 {address}"))
                    };
                    if open.clicked() {
                        host::open(&format!("http://{address}"));
                    }
                },
            );
            if back {
                self.page = Page::Docker(Shelf::Containers);
            }
            self.all_news(ui, &machine.name);
            choice(ui, &VIEWS, &mut self.view);
            match self.view {
                View::Log => self.container_log(ui, id),
                View::Info => page_inside(ui, "info", |ui| self.info(ui, &machine, its)),
                View::Files => self.files(ui, &machine, its),
                View::Usage => self.usage_of(ui, &machine, its),
            }
        });
    }

    pub fn project_page(&mut self, ui: &mut Ui, name: &str) {
        let Some((machine, docker)) = self.ready(ui, Shelf::Containers.name()) else { return };
        let its: Vec<_> = docker.containers.iter().filter(|its| its.project == name).collect();
        whole(ui, |ui| {
            let running = its.iter().filter(|its| its.runs()).count();
            let about = count(format!("{running} 個執行中，共 {} 個", its.len()));
            if top(ui, "回到容器", name, about, |ui| self.project_buttons(ui, &machine, name, &its)) {
                self.page = Page::Docker(Shelf::Containers);
            }
            self.all_news(ui, &machine.name);
            self.container_log(ui, name);
        });
    }

    fn container_log(&mut self, ui: &mut Ui, id: &str) {
        let Some((_, feed)) = &self.container_logs else { return };
        if tail(ui, &mut self.search_log, feed, id) {
            self.container_logs = None;
        }
    }

    pub fn build_page(&mut self, ui: &mut Ui, id: &str, name: &str) {
        if self.ready(ui, Shelf::Builds.name()).is_none() {
            return;
        }
        whole(ui, |ui| {
            if top(ui, "回到建置", name, |_| {}, |_| {}) {
                self.page = Page::Docker(Shelf::Builds);
            }
            let Some((_, feed)) = &self.build_log else { return };
            if tail(ui, &mut self.search_log, feed, id) {
                self.build_log = None;
            }
        });
    }

    /// What Docker says about a container.
    fn info(&self, ui: &mut Ui, machine: &Machine, container: &Container) {
        let Some((_, feed)) = &self.inspected else { return };
        let answer: Value = serde_json::from_slice(&feed.seen.lock().expect("no thread panics")).unwrap_or_default();
        let its = &answer[0];
        if its.is_null() {
            dim(ui, if feed.ended() { "讀不到這個容器的資訊。" } else { "正在讀取…" });
            return;
        }
        let text = |of: &Value| of.as_str().unwrap_or_default().to_string();
        let texts = |of: &Value| of.as_array().into_iter().flatten().map(text).collect::<Vec<_>>();
        let entries = |of: &Value| of.as_object().cloned().into_iter().flatten().collect::<Vec<_>>();
        let command: Vec<_> = std::iter::once(text(&its["Path"])).chain(texts(&its["Args"])).collect();
        let started = read_time(&text(&its["State"]["StartedAt"])).filter(|_| container.runs()).map(ago);
        let again = match its["HostConfig"]["RestartPolicy"]["Name"].as_str() {
            Some("always") => "結束後一律重新啟動",
            Some("unless-stopped") => "隨 Docker 啟動，除非自己停止它",
            Some("on-failure") => "失敗時重新啟動",
            _ => "不會",
        };
        let mut about = vec![
            ("映像檔".into(), container.image.clone()),
            ("指令".into(), command.join(" ")),
            ("ID".into(), container.id.chars().take(12).collect()),
            ("建立".into(), ago(container.created)),
        ];
        if !container.address.is_empty() {
            let why =
                if machine.names { "" } else { "（打不開：Windows 的連接埠 80 有別的程式在用）" };
            about.insert(0, ("網址".into(), format!("http://{}{why}", container.address)));
        }
        about.extend(started.map(|started| ("啟動".into(), started)));
        about.push(("自動重新啟動".into(), again.into()));
        facts(ui, "容器", &about);

        let mut ports = Vec::new();
        for (port, places) in entries(&its["NetworkSettings"]["Ports"]) {
            let outside: Option<u16> = places[0]["HostPort"].as_str().and_then(|port| port.parse().ok());
            let reached = |outside| machine.ports.iter().find(|its| its.machine == outside && its.problem.is_empty());
            let value = match outside {
                None => "沒有對外".into(),
                Some(outside) => match reached(outside) {
                    Some(port) => format!("localhost:{}", port.windows),
                    None => format!("虛擬機的 {outside}，Windows 連不到"),
                },
            };
            ports.push((port, value));
        }
        facts(ui, "連接埠", &ports);

        let mount = |mount: &Value| {
            let from = match mount["Type"].as_str() {
                Some("volume") => format!("Volume {}", text(&mount["Name"])),
                _ => match text(&mount["Source"]).strip_prefix("/mnt/c/") {
                    Some(inside) => format!("C:\\{}", inside.replace('/', "\\")),
                    None => text(&mount["Source"]),
                },
            };
            let only = if mount["RW"] == false { "，唯讀" } else { "" };
            (text(&mount["Destination"]), format!("{from}{only}"))
        };
        facts(ui, "掛載", &its["Mounts"].as_array().into_iter().flatten().map(mount).collect::<Vec<_>>());
        let network = |(name, its): (String, Value)| (name, text(&its["IPAddress"]));
        let networks = entries(&its["NetworkSettings"]["Networks"]).into_iter().map(network);
        facts(ui, "網路", &networks.collect::<Vec<_>>());
        let variables = texts(&its["Config"]["Env"]).into_iter().map(|line| (String::new(), line));
        facts(ui, "環境變數", &variables.collect::<Vec<_>>());
    }

    /// The folder or file of a container that `self.path` is.
    fn files(&mut self, ui: &mut Ui, machine: &Machine, its: &Container) {
        if !its.runs() {
            dim(ui, "啟動後才看得到裡面的檔案。");
            return;
        }
        let Some(look) = &self.inside else { return };
        let seen = match look.feed.ended() {
            true => {
                let read = || read_inside(&look.feed.seen.lock().expect("no thread panics")).map(Rc::new);
                Some(look.seen.get_or_init(read).clone())
            }
            false => None,
        };
        let why = look.feed.failure().and_then(|notice| notice.say(""));
        let path = self.path.clone();
        ui.horizontal(|ui| {
            self.way(ui, &path);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| match seen.as_ref().and_then(Option::as_deref) {
                Some(Inside::Folder(_)) => {
                    if icon_button(ui, icon::RESTART, "重新整理").clicked() {
                        self.inside = None;
                    }
                    if button(ui, Kind::Plain, "放進檔案…").clicked() {
                        let (machine, container) = (machine.name.clone(), its.id.clone());
                        (self.pick)(Pick::FileFor { machine, container, folder: path.clone() });
                    }
                }
                Some(Inside::File { .. }) if button_with(ui, Kind::Plain, icon::SAVE, "存到電腦…").clicked() => {
                    self.pick_place(machine, its, &path, false);
                }
                _ => {}
            });
        });
        match seen.as_ref().map(Option::as_deref) {
            None => drop(dim(ui, "正在讀取…")),
            Some(None) => problem(ui, &why.unwrap_or("讀不到這裡。".into())),
            Some(Some(Inside::Folder(all))) if all.is_empty() => drop(dim(ui, "這個資料夾是空的。")),
            Some(Some(Inside::Folder(all))) => {
                table_with(ui, "files", FLAT, all.len(), |ui, number| {
                    if let Some(number) = number {
                        self.file_line(ui, machine, its, &path, &all[number]);
                    }
                });
            }
            Some(Some(Inside::File { bytes, lines: None, .. })) => {
                dim(ui, format!("這不是文字檔，大小是 {}。可以存到電腦再打開。", size_of(*bytes)));
            }
            Some(Some(Inside::File { lines: Some(lines), cut, .. })) => {
                if *cut {
                    dim(ui, "檔案太大，只顯示最前面的 1 MB。");
                }
                text_lines(ui, ("file", &path), "這個檔案是空的。", false, lines.len(), |number| {
                    &lines[number]
                });
            }
        }
    }

    /// The folders that lead to a path, to go back to them.
    fn way(&mut self, ui: &mut Ui, path: &str) {
        const SHOWN: usize = 4;
        ui.spacing_mut().item_spacing.x = 0.0;
        let names: Vec<_> = path.split('/').filter(|name| !name.is_empty()).collect();
        let to = |count: usize| format!("/{}", names[..count].join("/"));
        let hidden = names.len().saturating_sub(SHOWN);
        if button(ui, Kind::Quiet, "/").on_hover_text("最上層").clicked() {
            self.path = to(0);
        }
        if hidden > 0 && button(ui, Kind::Quiet, "…").on_hover_text(to(hidden)).clicked() {
            self.path = to(hidden);
        }
        for (number, name) in names.iter().enumerate().skip(hidden) {
            let (_, arrow) = ui.allocate_space(vec2(12.0, look::HEIGHT));
            icon_in(ui, arrow, icon::RIGHT, 9.0, look(ui).dim);
            if button(ui, Kind::Quiet, name).clicked() {
                self.path = to(number + 1);
            }
        }
    }

    fn file_line(&mut self, ui: &mut Ui, machine: &Machine, its: &Container, folder: &str, file: &Entry) {
        const TIME: f32 = 110.0;
        let (inside, opens) = (file.kind == "folder", file.kind != "other");
        let click = if opens { Click::Opens } else { Click::Nothing };
        let (rect, response) = space_of(ui, FLAT, &file.name, &file.name, click);
        let y = rect.center().y;
        let (icon, color) = if inside { (icon::INSIDE, look(ui).accent) } else { (icon::FILE, look(ui).dim) };
        icon_in(ui, Rect::from_center_size(pos2(rect.left() + 22.0, y), vec2(16.0, 16.0)), icon, 15.0, color);
        let button = Rect::from_min_size(
            pos2(rect.right() - 8.0 - look::HEIGHT, y - look::HEIGHT / 2.0),
            vec2(look::HEIGHT, look::HEIGHT),
        );
        let time = button.left() - 12.0;
        words(ui, pos2(time, y), Align2::RIGHT_CENTER, &ago(file.changed), Words::Small, TIME);
        if !inside {
            words(ui, pos2(time - TIME, y), Align2::RIGHT_CENTER, &size_of(file.bytes), Words::Small, 80.0);
        }
        let name = if file.to.is_empty() { file.name.clone() } else { format!("{} → {}", file.name, file.to) };
        let left = rect.left() + 42.0;
        words(ui, pos2(left, y), Align2::LEFT_CENTER, &name, Words::Plain, time - TIME - 90.0 - left);
        let path = format!("{}/{}", folder.trim_end_matches('/'), file.name);
        if opens {
            let mut right = ui.new_child(UiBuilder::new().id_salt(&file.name).max_rect(button));
            if icon_button(&mut right, icon::SAVE, &format!("把 {} 存到電腦…", file.name)).clicked() {
                self.pick_place(machine, its, &path, inside);
            }
        }
        if response.clicked() {
            self.path = path;
        }
    }

    /// Asks where to put something of a container. A folder becomes a tar file, which keeps all of it.
    fn pick_place(&mut self, machine: &Machine, its: &Container, path: &str, folder: bool) {
        let what = path.rsplit('/').next().unwrap_or_default().to_string();
        let copy = format!("docker cp --follow-link {} -", quote(&format!("{}:{path}", its.id)));
        let (name, command) = match folder {
            true => (for_windows(&what, ".tar"), copy),
            false => (for_windows(&what, ""), format!("{copy} | tar -xOf -")),
        };
        let args = ["sh".into(), "-c".into(), command].into();
        (self.pick)(Pick::Save { machine: machine.name.clone(), name, what, args });
    }

    pub fn save(&mut self, machine: &str, what: String, args: Vec<String>, to: PathBuf) {
        let args: Vec<_> = args.iter().map(String::as_str).collect();
        let job = self.new_job(machine, &what);
        self.start(&job, order_with(&what, &format!("正在存成 {}…", file_name(&to)), &args, Some(Through::To(to))));
    }

    pub fn bring_file(&mut self, machine: &str, container: &str, folder: &str, from: PathBuf) {
        let name = file_name(&from);
        let (file, to) = (quote(&name), quote(&format!("{container}:{}/", folder.trim_end_matches('/'))));
        let command = format!(
            "t=$(mktemp -d -p /var/tmp) && cat >\"$t\"/{file} && docker cp \"$t\"/{file} {to}; code=$?; rm -r \"$t\"; exit $code"
        );
        let begin = format!("正在放進 {name}…");
        let job = self.new_job(machine, &name);
        self.start(&job, order_with(&name, &begin, &["sh", "-c", &command], Some(Through::From(from))));
    }

    pub fn bring_image(&mut self, machine: &str, from: PathBuf) {
        let name = file_name(&from);
        let work = order_with(&name, &format!("正在匯入 {name}…"), &["docker", "load"], Some(Through::From(from)));
        let job = self.new_job(machine, &name);
        self.start(&job, work);
    }

    fn builds(&mut self, ui: &mut Ui, machine: &Machine) {
        let Some((_, feed)) = &self.builds else { return };
        let (ended, failed) = (feed.ended(), feed.failure().and_then(|notice| notice.say("")));
        let all = read_builds(&feed.seen.lock().expect("no thread panics"));
        let about = if ended && failed.is_none() { format!("共 {} 個", all.len()) } else { String::new() };
        top(ui, "", Shelf::Builds.name(), count(about), |ui| {
            self.switch_docker(ui, machine);
            if icon_button(ui, icon::RESTART, "重新整理").clicked() {
                self.builds = None;
            }
            ui.add_enabled_ui(!all.is_empty(), |ui| {
                if button(ui, Kind::Plain, "清理…").clicked() {
                    self.question = Some(Question::Sure {
                        heading: "要刪除全部的建置記錄嗎？".into(),
                        text: format!("會刪除 {} 個記錄。建立好的映像檔會留著。", all.len()),
                        yes: "刪除",
                        job: self.new_job(&machine.name, "builds"),
                        work: vec![order(BUILDS, "正在刪除…", &["docker", "buildx", "history", "rm", "--all"])],
                    });
                }
            });
            search_field(ui, &mut self.search);
        });
        self.all_news(ui, &machine.name);
        let found = self.found(&all, |build| build.name.clone());
        if let Some(why) = failed {
            problem(ui, &why);
        } else if found.is_empty() {
            let none = "還沒有記錄。用 docker build 或 docker compose build 建立映像檔後，過程會留在這裡。";
            let text = match (ended, all.is_empty()) {
                (false, _) => "正在讀取…",
                (true, true) => none,
                (true, false) => "沒有符合的記錄。",
            };
            dim(ui, text);
        } else {
            table(ui, "builds", found.len(), |ui, number| {
                if let Some(number) = number {
                    self.build_line(ui, machine, found[number]);
                }
            });
        }
    }

    fn build_line(&mut self, ui: &mut Ui, machine: &Machine, build: &Build) {
        let name = if build.name.is_empty() { "沒有名稱" } else { &build.name };
        let (rect, response) = space(ui, &build.id, name, Click::Opens);
        let colors = look(ui);
        let tile = tile_at(rect, rect.left() + 12.0);
        plain_tile(ui, tile, icon::BUILD);
        let (state, color) = match build.state.as_str() {
            "Completed" => ("完成", colors.good),
            "Running" => ("正在建立", colors.accent),
            "Canceled" => ("取消了", colors.dim),
            _ => ("失敗", colors.bad),
        };
        state_dot(ui, rect, tile, Some(color));
        let (begin, end) = (read_time(&build.begin), read_time(&build.end));
        let when = begin.map(|begin| format!(" · {}", ago(begin))).unwrap_or_default();
        let cached = if build.cached == 0 { String::new() } else { format!("，{} 步用快取", build.cached) };
        let about = format!("{state}{when} · {} 步{cached}", build.steps);
        let took = match begin.zip(end).map(|(begin, end)| end.saturating_sub(begin)) {
            Some(0) => "不到 1 秒".into(),
            Some(seconds @ ..60) => format!("{seconds} 秒"),
            Some(seconds) => format!("{} 分 {} 秒", seconds / 60, seconds % 60),
            None => String::new(),
        };
        let ends = rect.right() - 12.0 - BUTTONS - 16.0;
        words(ui, pos2(ends, rect.center().y), Align2::RIGHT_CENTER, &took, Words::Plain, 100.0);
        two_lines(ui, tile.right() + 12.0, ends - 110.0, rect.center().y, name, &about);
        let job = format!("{}/build:{}", machine.name, build.id);
        let mut right = buttons(ui, rect, &build.id);
        right.add_enabled_ui(!self.jobs.contains_key(&job), |ui| {
            if icon_button(ui, icon::DELETE, &format!("刪除 {name} 的記錄")).clicked() {
                self.start(&job, order(BUILDS, "正在刪除…", &["docker", "buildx", "history", "rm", &build.id]));
            }
        });
        if response.clicked() {
            self.open(Page::Build(build.id.clone(), name.into()));
        }
    }

    fn usage_of(&mut self, ui: &mut Ui, machine: &Machine, its: &Container) {
        if !its.runs() {
            dim(ui, "啟動後才有用量。");
            return;
        }
        let colors = look(ui);
        let samples: Vec<_> = self.used.get(&its.id).into_iter().flatten().copied().collect();
        ui.columns(2, |columns| {
            let [first, second] = columns else { return };
            card(first, |ui| {
                figure(ui, "CPU", &format!("{}%", its.load), &format!("{} 核一起算", machine.size.cpus));
                graph(ui, 2.0 * GRAPH, &points(&samples, |sample| sample.load, 100), colors.accent);
            });
            card(second, |ui| {
                figure(ui, "記憶體", &gigabytes(its.held), &format!("虛擬機有 {}", gigabytes(machine.size.memory)));
                let most = samples.iter().map(|sample| sample.held).max().unwrap_or(0).max(its.held) * 5 / 4;
                graph(ui, 2.0 * GRAPH, &points(&samples, |sample| sample.held, most), colors.accent);
            });
        });
        dim(ui, "最近兩分鐘。");
        ui.request_repaint_after(Duration::from_secs(1));
    }

    pub fn run_page(&mut self, ui: &mut Ui) {
        let Some((machine, docker)) = self.ready(ui, "新增容器") else { return };
        heading(ui, "新增容器");
        let wrong = self.to_run.problems();
        let bar = Frame::new().fill(look(ui).window).inner_margin(Margin::symmetric(28, 14));
        egui::Panel::bottom("run").frame(bar).show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                let right = !self.to_run.image.trim().is_empty() && wrong.iter().all(Option::is_none);
                ui.add_enabled_ui(right, |ui| {
                    if button(ui, Kind::Main, "執行").clicked() {
                        self.run(&machine.name, &docker);
                    }
                });
                if button(ui, Kind::Plain, "取消").clicked() {
                    self.page = Page::Docker(Shelf::Containers);
                }
                dim(ui, "電腦裡還沒有這個映像檔時會先下載。");
            });
        });
        page(ui, "run", |ui| {
            const WIDE: f32 = 340.0;
            let [name, ports, variables, mounts] = wrong;
            let its = &mut self.to_run;
            let mistake = |ui: &mut Ui, wrong: Option<&str>| wrong.into_iter().for_each(|wrong| problem(ui, wrong));
            title(ui, "容器");
            card(ui, |ui| {
                row(ui, "映像檔", "Docker Hub 或其他地方的名稱。", |ui| {
                    field(ui, &mut its.image, "nginx:alpine", WIDE, "要執行的映像檔");
                });
                line(ui);
                row(ui, "名稱", "不填時由 Docker 取一個。", |ui| {
                    field(ui, &mut its.name, "", WIDE, "名稱");
                });
                mistake(ui, name);
                line(ui);
                row(ui, "連接埠", "左邊是 localhost 的，右邊是容器的。可以不填。", |ui| {
                    field(ui, &mut its.ports, "8080:80", WIDE, "連接埠");
                });
                mistake(ui, ports);
            });
            title(ui, "更多設定");
            card(ui, |ui| {
                tall_row(ui, "掛載", "Windows 的資料夾或 Volume，一行一個。", |ui| {
                    area(ui, &mut its.mounts, "C:\\資料:/data", WIDE, "掛載");
                });
                mistake(ui, mounts);
                line(ui);
                tall_row(ui, "環境變數", "一行一個，可以貼上 .env 的內容。", |ui| {
                    area(ui, &mut its.variables, "TZ=Asia/Taipei", WIDE, "環境變數");
                });
                mistake(ui, variables);
                line(ui);
                row(ui, "指令", "不填時用映像檔自己的。", |ui| {
                    field(ui, &mut its.command, "", WIDE, "指令");
                });
                line(ui);
                row(ui, "隨 Docker 啟動", "虛擬機開機後自己啟動，除非停止過它。", |ui| {
                    if switch(ui, its.always, "隨 Docker 啟動").clicked() {
                        its.always = !its.always;
                    }
                });
            });
        });
    }

    fn run(&mut self, machine: &str, docker: &Docker) {
        let to_run = std::mem::take(&mut self.to_run);
        let image = to_run.image.trim();
        let there = docker.images.iter().any(|its| is_image(its, image));
        let what = to_run.known_as();
        let pull = (!there).then(|| Work::Pull(image.into()));
        let job = self.new_job(machine, what);
        self.start_all(&job, pull.into_iter().chain([Work::Run(to_run)]).collect());
        self.page = Page::Docker(Shelf::Containers);
    }

    fn images(&mut self, ui: &mut Ui, machine: &Machine, docker: &Docker) {
        let using = |image: &Image| docker.containers.iter().filter(|its| its.image_id == image.id).collect::<Vec<_>>();
        let unused: Vec<_> = docker.images.iter().filter(|image| using(image).is_empty()).collect();
        let all = self.found(&docker.images, |image| image.names.join(" "));
        if self.chosen.is_some() {
            let can: Vec<_> = all.iter().map(|image| image.id.as_str()).collect();
            self.top_of_chosen(ui, &can, |app, ui, ids| {
                let its: Vec<_> = all.iter().filter(|image| ids.contains(&image.id.as_str())).collect();
                let used = its.iter().filter(|image| !using(image).is_empty()).count();
                ui.add_enabled_ui(used == 0, |ui| {
                    let delete = button(ui, Kind::Danger, "刪除…");
                    if delete.on_disabled_hover_text(format!("{used} 個有容器在用")).clicked() {
                        let names: Vec<_> = its.iter().map(|image| name_of(image)).collect();
                        let names: Vec<_> = names.iter().map(String::as_str).collect();
                        let text = format!("會刪除 {}。自己建立的要重新建立才有，其他的可以再下載。", some(&names));
                        let all: Vec<_> = its.iter().flat_map(|image| all_of(image)).collect();
                        let heading = format!("要刪除這 {} 個映像檔嗎？", its.len());
                        app.delete_all(&machine.name, heading, text, &["image", "rm"], &all, None);
                    }
                });
                let named: Vec<_> = its.iter().filter(|image| !image.names.is_empty()).collect();
                if takes_images(machine) {
                    ui.add_enabled_ui(!named.is_empty(), |ui| {
                        if button(ui, Kind::Plain, "送到 Kubernetes").clicked() {
                            let all = named.iter().flat_map(|image| all_of(image)).map(String::from).collect();
                            let job = app.new_job(&machine.name, "image");
                            app.start(&job, Work::Load(format!("{} 個映像檔", named.len()), all));
                            app.chosen = None;
                        }
                    });
                }
                if button(ui, Kind::Plain, "匯出…").clicked() {
                    let all: Vec<_> = its.iter().flat_map(|image| all_of(image)).collect();
                    app.export(&machine.name, "images", &all);
                    app.chosen = None;
                }
            });
        } else {
            self.top_of_images(ui, machine, docker, &unused);
        }
        ui.horizontal(|ui| {
            let typed = field(ui, &mut self.to_pull, "例如 nginx:alpine", 300.0, "要下載的映像檔");
            let entered = typed.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            let name = self.to_pull.trim().to_string();
            let job = format!("{}/{NEW}{name}", machine.name);
            ui.add_enabled_ui(!name.is_empty() && !self.jobs.contains_key(&job), |ui| {
                let clicked = button(ui, Kind::Plain, "下載").clicked();
                if clicked || entered && ui.is_enabled() {
                    self.to_pull.clear();
                    self.start(&job, Work::Pull(name));
                }
            });
            if button(ui, Kind::Plain, "匯入…").on_hover_text("docker save 或這裡的「匯出」存的檔案").clicked()
            {
                (self.pick)(Pick::Image(machine.name.clone()));
            }
        });
        self.all_news(ui, &machine.name);
        if all.is_empty() {
            dim(ui, if docker.images.is_empty() { "還沒有映像檔。" } else { "沒有符合的映像檔。" });
            return;
        }
        table(ui, "images", all.len(), |ui, number| {
            let Some(image) = number.map(|number| all[number]) else { return };
            let (id, name, its) = (id_of(image), name_of(image), using(image));
            let more = match image.names.len() {
                0 | 1 => String::new(),
                many => format!(" · 還有 {} 個名稱", many - 1),
            };
            let about = format!("{} · {}建立{more}", users(&its), ago(image.created));
            let picture = if image.names.is_empty() { Err(icon::IMAGE) } else { Ok(short(&name)) };
            let size = if image.size == 0 { "不到 1 MB".into() } else { gigabytes(image.size) };
            let right = thing(self, ui, &image.id, true, picture, [&name, &about, &size]);
            let Some(mut right) = right else { return };
            let job = format!("{}/image:{id}", machine.name);
            let more = icon_button(&mut right, icon::MORE, &format!("更多 {name}"));
            egui::Popup::menu(&more).show(|ui| {
                ui.set_min_width(180.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                if takes_images(machine) {
                    ui.add_enabled_ui(!image.names.is_empty(), |ui| {
                        if button_with(ui, Kind::Quiet, icon::KUBERNETES, "送到 Kubernetes").clicked() {
                            let job = self.new_job(&machine.name, "image");
                            let all = all_of(image).into_iter().map(String::from).collect();
                            self.start(&job, Work::Load(name.clone(), all));
                            ui.close();
                        }
                    });
                }
                if button_with(ui, Kind::Quiet, icon::SAVE, "匯出…").clicked() {
                    self.export(&machine.name, &name, &all_of(image));
                    ui.close();
                }
                if button_with(ui, Kind::Quiet, icon::COPY, "複製名稱").clicked() {
                    ui.copy_text(name.clone());
                    ui.close();
                }
            });
            right.add_enabled_ui(its.is_empty() && !self.jobs.contains_key(&job), |ui| {
                if icon_button(ui, icon::DELETE, &format!("刪除 {name}…")).clicked() {
                    let command = [vec!["docker", "image", "rm"], all_of(image)].concat();
                    self.question = Some(Question::Sure {
                        heading: format!("要刪除 {name} 嗎？"),
                        text: "自己建立的要重新建立才有，其他的可以再下載。".into(),
                        yes: "刪除",
                        job: job.clone(),
                        work: vec![order(&name, "正在刪除…", &command)],
                    });
                }
            });
            if icon_button(&mut right, icon::START, &format!("用 {name} 新增容器")).clicked() {
                let image = tags_of(image).first().map_or(id, |tag| tag.to_string());
                self.to_run = ToRun { image, ..ToRun::default() };
                self.page = Page::Run;
            }
        });
    }

    fn export(&mut self, machine: &str, name: &str, all: &[&str]) {
        let last = name.rsplit('/').next().unwrap_or(name);
        (self.pick)(Pick::Save {
            machine: machine.into(),
            name: for_windows(last, ".tar"),
            what: name.into(),
            args: ["docker", "save"].iter().chain(all).map(|word| word.to_string()).collect(),
        });
    }

    fn top_of_images(&mut self, ui: &mut Ui, machine: &Machine, docker: &Docker, unused: &[&Image]) {
        top(ui, "", "映像檔", count(format!("共 {} 個", docker.images.len())), |ui| {
            self.switch_docker(ui, machine);
            ui.add_enabled_ui(!unused.is_empty(), |ui| {
                if button(ui, Kind::Plain, "清理…").clicked() {
                    let text = format!("會刪除沒有容器在用的 {} 個映像檔，和建立映像檔時留下的快取。自己建立的要重新建立，其他的可以再下載。", unused.len());
                    let all: Vec<_> = unused.iter().flat_map(|image| all_of(image)).collect();
                    let cache = order("清理", "正在清理…", &["docker", "builder", "prune", "--force"]);
                    let heading = "要刪除沒在用的映像檔嗎？".into();
                    self.delete_all(&machine.name, heading, text, &["image", "rm"], &all, Some(cache));
                }
            });
            self.choose_button(ui, !docker.images.is_empty());
            search_field(ui, &mut self.search);
        });
    }

    pub fn found<'a, T>(&self, all: &'a [T], name: impl Fn(&T) -> String) -> Vec<&'a T> {
        let search = self.search.trim().to_lowercase();
        all.iter().filter(|its| search.is_empty() || name(its).to_lowercase().contains(&search)).collect()
    }

    fn volumes(&mut self, ui: &mut Ui, machine: &Machine, docker: &Docker) {
        let using =
            |name: &String| docker.containers.iter().filter(|its| its.volumes.contains(name)).collect::<Vec<_>>();
        let unused: Vec<_> = docker.volumes.iter().map(|its| &its.name).filter(|name| using(name).is_empty()).collect();
        let all = self.found(&docker.volumes, |its| format!("{} {}", its.name, its.project));
        let command = ["volume", "rm"];
        if self.chosen.is_some() {
            let can: Vec<_> = all.iter().filter(|its| using(&its.name).is_empty()).map(|its| &*its.name).collect();
            self.top_of_chosen(ui, &can, |app, ui, names| {
                if button(ui, Kind::Danger, "刪除…").clicked() {
                    let text = format!("會刪除 {} 和裡面的檔案，救不回來。", some(names));
                    let heading = format!("要刪除這 {} 個 Volume 嗎？", names.len());
                    app.delete_all(&machine.name, heading, text, &command, names, None);
                }
            });
        } else {
            top(ui, "", "Volume", count(format!("共 {} 個", docker.volumes.len())), |ui| {
                self.switch_docker(ui, machine);
                ui.add_enabled_ui(!unused.is_empty(), |ui| {
                    if button(ui, Kind::Plain, "清理…").clicked() {
                        let text = format!("會刪除沒有容器在用的 {} 個 Volume 和裡面的檔案，救不回來。", unused.len());
                        let all: Vec<_> = unused.iter().map(|name| name.as_str()).collect();
                        let heading = "要刪除沒在用的 Volume 嗎？".into();
                        self.delete_all(&machine.name, heading, text, &command, &all, None);
                    }
                });
                self.choose_button(ui, !unused.is_empty());
                search_field(ui, &mut self.search);
            });
        }
        self.all_news(ui, &machine.name);
        if all.is_empty() {
            let none = "還沒有 Volume。它是容器放資料的地方，容器刪掉後還會在。";
            dim(ui, if docker.volumes.is_empty() { none } else { "沒有符合的 Volume。" });
            return;
        }
        let sizes = self.sizes_of_volumes();
        table(ui, "volumes", all.len(), |ui, number| {
            let Some(volume) = number.map(|number| all[number]) else { return };
            let (name, its) = (&volume.name, using(&volume.name));
            let of = if volume.project.is_empty() { String::new() } else { format!(" · {}", volume.project) };
            let size = match &sizes {
                Some(sizes) => sizes.get(name).map_or("–", String::as_str),
                None => "計算中",
            };
            let about = format!("{}{of}", users(&its));
            let right = thing(self, ui, name, its.is_empty(), Err(icon::VOLUME), [name, &about, size]);
            let Some(mut right) = right else { return };
            let job = format!("{}/volume:{name}", machine.name);
            right.add_enabled_ui(its.is_empty() && !self.jobs.contains_key(&job), |ui| {
                if icon_button(ui, icon::DELETE, &format!("刪除 {name}…")).clicked() {
                    self.question = Some(Question::Sure {
                        heading: format!("要刪除 {} 嗎？", shortened(name)),
                        text: "裡面的檔案會一起刪掉，救不回來。".into(),
                        yes: "刪除",
                        job: job.clone(),
                        work: vec![order(name, "正在刪除…", &["docker", "volume", "rm", name])],
                    });
                }
            });
            if icon_button(&mut right, icon::COPY, &format!("複製 {name} 的名稱")).clicked() {
                right.copy_text(name.clone());
            }
        });
    }

    /// None until Docker has measured them.
    fn sizes_of_volumes(&self) -> Option<BTreeMap<String, String>> {
        let (_, feed) = self.sizes.as_ref().filter(|(_, feed)| feed.ended())?;
        let answer: Value = serde_json::from_slice(&feed.seen.lock().expect("no thread panics")).unwrap_or_default();
        let text = |of: &Value| of.as_str().unwrap_or_default().to_string();
        let volumes = answer["Volumes"].as_array().into_iter().flatten();
        Some(volumes.map(|its| (text(&its["Name"]), spaced(&text(&its["Size"])))).collect())
    }

    fn networks(&mut self, ui: &mut Ui, machine: &Machine, docker: &Docker) {
        let using =
            |name: &String| docker.containers.iter().filter(|its| its.networks.contains(name)).collect::<Vec<_>>();
        let own = |name: &String| !BUILT_IN.contains(&name.as_str());
        let names = docker.networks.iter().map(|its| &its.name);
        let unused: Vec<_> = names.filter(|name| own(name) && using(name).is_empty()).collect();
        let all = self.found(&docker.networks, |its| format!("{} {}", its.name, its.project));
        let command = ["network", "rm"];
        if self.chosen.is_some() {
            let can = all.iter().map(|its| &its.name).filter(|name| own(name) && using(name).is_empty());
            let can: Vec<_> = can.map(String::as_str).collect();
            self.top_of_chosen(ui, &can, |app, ui, names| {
                if button(ui, Kind::Danger, "刪除…").clicked() {
                    let text = format!("會刪除 {}。用到的 Compose 專案下次啟動時會再建立。", some(names));
                    let heading = format!("要刪除這 {} 個網路嗎？", names.len());
                    app.delete_all(&machine.name, heading, text, &command, names, None);
                }
            });
        } else {
            top(ui, "", "網路", count(format!("共 {} 個", docker.networks.len())), |ui| {
                self.switch_docker(ui, machine);
                ui.add_enabled_ui(!unused.is_empty(), |ui| {
                    if button(ui, Kind::Plain, "清理…").clicked() {
                        let text = format!("會刪除沒有容器在用的 {} 個網路。Docker 內建的會留著。", unused.len());
                        let all: Vec<_> = unused.iter().map(|name| name.as_str()).collect();
                        let heading = "要刪除沒在用的網路嗎？".into();
                        self.delete_all(&machine.name, heading, text, &command, &all, None);
                    }
                });
                self.choose_button(ui, !unused.is_empty());
                search_field(ui, &mut self.search);
            });
        }
        self.all_news(ui, &machine.name);
        if all.is_empty() {
            dim(ui, "沒有符合的網路。");
            return;
        }
        table(ui, "networks", all.len(), |ui, number| {
            let Some(network) = number.map(|number| all[number]) else { return };
            let (name, its) = (&network.name, using(&network.name));
            let subnet = if network.subnet.is_empty() { String::new() } else { format!(" · {}", network.subnet) };
            let about = format!("{} · {}{subnet}", users(&its), network.driver);
            let (own, kind) = (own(name), if own(name) { "" } else { "內建" });
            let can = own && its.is_empty();
            let Some(mut right) = thing(self, ui, name, can, Err(icon::NETWORK), [name, &about, kind]) else { return };
            let job = format!("{}/network:{name}", machine.name);
            if !own {
                return;
            }
            right.add_enabled_ui(its.is_empty() && !self.jobs.contains_key(&job), |ui| {
                if icon_button(ui, icon::DELETE, &format!("刪除 {name}…")).clicked() {
                    self.question = Some(Question::Sure {
                        heading: format!("要刪除 {name} 嗎？"),
                        text: "用到它的 Compose 專案下次啟動時會再建立。".into(),
                        yes: "刪除",
                        job: job.clone(),
                        work: vec![order(name, "正在刪除…", &["docker", "network", "rm", name])],
                    });
                }
            });
        });
    }

    /// In the settings of a machine.
    pub fn docker_switch(&mut self, ui: &mut Ui, machine: &Machine, busy: bool) {
        let name = &machine.name;
        let (state, about) = match (machine.docker, machine.docker_installed) {
            (true, _) => ("已經啟用", "在左邊的「Docker」看容器，在終端機裡用 docker 指令。"),
            (false, true) => ("已經停用", "它還裝在這台裡面，不用再下載。"),
            (false, false) => ("沒有啟用", "第一次會下載約 110 MB，裝在這台裡面。"),
        };
        row(ui, state, about, |ui| {
            ui.add_enabled_ui(!busy, |ui| {
                if !machine.docker {
                    if button(ui, Kind::Plain, "啟用 Docker").clicked() {
                        self.docker_of = Some(name.clone());
                        self.page = Page::Docker(Shelf::Containers);
                        self.start(name, Work::Docker(true));
                    }
                } else if button(ui, Kind::Plain, "停用…").clicked() {
                    self.question = Some(ask_to_stop(machine));
                }
            });
        });
    }
}

fn ask_to_stop(machine: &Machine) -> Question {
    let text = if machine.kubernetes && machine.cluster.is_empty() {
        "執行中的容器會停止，Kubernetes 會一起停用，之後要另外啟用。下載的檔案、容器和資料都會留著。"
    } else {
        "執行中的容器會停止。下載的檔案、容器和資料都會留著，重新啟用時不用再下載。"
    };
    Question::Sure {
        heading: format!("要停用 {} 的 Docker 嗎？", machine.name),
        text: text.into(),
        yes: "停用",
        job: machine.name.clone(),
        work: vec![Work::Docker(false)],
    }
}

/// What something writes. Returns whether to ask for it again.
pub fn tail(ui: &mut Ui, wanted: &mut String, feed: &Feed<Tail>, id: &str) -> bool {
    let tail = feed.seen.lock().expect("no thread panics");
    if let Some(why) = feed.failure().and_then(|notice| notice.say("")) {
        let again = card(ui, |ui| {
            problem(ui, &why);
            button(ui, Kind::Plain, "再試一次").clicked()
        });
        if again || tail.lines.is_empty() {
            return again;
        }
    }
    ui.horizontal(|ui| {
        field(ui, wanted, "在記錄裡找", 260.0, "在記錄裡找");
        if tail.lines.len() == Tail::LINES {
            dim(ui, format!("只留最後 {} 行", Tail::LINES));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_enabled_ui(!tail.lines.is_empty(), |ui| {
                if button_with(ui, Kind::Plain, icon::COPY, "全部複製").clicked() {
                    ui.copy_text(tail.lines.iter().map(|line| format!("{line}\n")).collect());
                }
            });
        });
    });
    let search = wanted.trim().to_lowercase();
    if search.is_empty() {
        // It takes a moment to ask, and Docker does not say that there is nothing.
        let wait = !feed.ended() && feed.since.elapsed() < Duration::from_secs(5);
        log_text(ui, id, if wait { "正在讀取…" } else { NO_LOG }, tail.lines.len(), |number| &tail.lines[number]);
        return false;
    }
    let found: Vec<_> = tail.lines.iter().filter(|line| line.to_lowercase().contains(&search)).collect();
    log_text(ui, (id, "found"), "沒有符合的記錄。", found.len(), |number| found[number]);
    false
}

fn size_of(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let unit = (0..3).find(|unit| bytes >> (10 * (unit + 1)) == 0).unwrap_or(3);
    match unit {
        0 => format!("{bytes} B"),
        _ => format!("{:.1} {}", bytes as f64 / f64::from(1 << (10 * unit)), UNITS[unit]),
    }
}

/// A volume without a name of its own has 64 characters.
fn shortened(name: &str) -> String {
    if name.chars().count() > 32 { format!("{}…", name.chars().take(12).collect::<String>()) } else { name.into() }
}

/// Like `page`, below something that stays.
fn page_inside(ui: &mut Ui, id: &str, content: impl FnOnce(&mut Ui)) {
    egui::ScrollArea::vertical().id_salt(id).auto_shrink(false).show(ui, |ui| {
        ui.set_max_width(ui.available_width().min(860.0));
        content(ui);
    });
}

/// "48.2 MB" for "48.2MB".
fn spaced(size: &str) -> String {
    let unit = size.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(size.len());
    format!("{} {}", &size[..unit], &size[unit..])
}
