//! The pages at the right.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use egui::{Align, Label, Layout, RichText, Slider, TextWrapMode, Ui, vec2};

use crate::app::{App, Page, Pick, Question, SHOWN, Sample, Tab, USER};
use crate::host::{self, ITSELF, Machine, Port, Power, SYSTEMS, Size, Work};
use crate::look::{
    self, GAP, Kind, button, button_with, card, choice, dim, field, graph, icon, icon_button, line, look, meter, page,
    row, switch, tile, title,
};

const LEAST_MEMORY: u32 = 512;
pub const LEAST_DISK: u32 = 5;
const LARGEST_DISK: u32 = 1000;

/// How many MB of QEMU have to be downloaded.
const QEMU: u32 = 48;

pub const NO_LOG: &str = "還沒有記錄。";

/// Tells a new vm-gui.exe that it takes the place of the one that is there.
pub const INSTEAD: &str = "--instead";

/// How high the graphs of the overview are.
pub const GRAPH: f32 = 40.0;

/// The log that is shown.
#[derive(Default)]
pub struct Log {
    kind: Option<Kept>,
    file: PathBuf,
    /// The length and the time of the file when it was read.
    state: Option<(u64, SystemTime)>,
    looked: Option<Instant>,
    text: String,
    /// Where each line begins.
    lines: Vec<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kept {
    Init,
    Docker,
    Kubernetes,
    Boot,
    Helper,
    Qemu,
}

const KEPT: [(Kept, &str); 6] = [
    (Kept::Init, "初始化腳本"),
    (Kept::Docker, "Docker 安裝"),
    (Kept::Kubernetes, "Kubernetes 安裝"),
    (Kept::Boot, "開機"),
    (Kept::Helper, "背景程式"),
    (Kept::Qemu, "QEMU"),
];

impl Kept {
    fn file(self) -> &'static str {
        match self {
            Self::Init => "init.log",
            Self::Docker => "docker.log",
            Self::Kubernetes => "kubernetes.log",
            Self::Boot => "serial.log",
            Self::Helper => "helper.log",
            Self::Qemu => "qemu.log",
        }
    }
}

impl Log {
    /// Reads the file again if it changed, at most once a second.
    fn follow(&mut self, file: PathBuf) {
        if self.file != file {
            *self = Self { kind: self.kind, file, ..Self::default() };
        } else if self.looked.is_some_and(|looked| looked.elapsed() < Duration::from_millis(900)) {
            return;
        }
        self.looked = Some(Instant::now());
        let state = self.file.metadata().and_then(|about| Ok((about.len(), about.modified()?))).ok();
        if state == self.state {
            return;
        }
        self.state = state;
        self.text = host::read_log(&self.file).unwrap_or_default();
        let text = self.text.trim_end();
        self.lines = std::iter::once(0).chain(text.match_indices('\n').map(|(at, _)| at + 1)).collect();
        if text.is_empty() {
            self.lines.clear();
        }
    }

    fn line(&self, number: usize) -> &str {
        let end = self.lines.get(number + 1).copied().unwrap_or(self.text.len());
        self.text[self.lines[number]..end].trim_end_matches('\n')
    }
}

pub fn gigabytes(megabytes: u32) -> String {
    if megabytes < 1024 {
        return format!("{megabytes} MB");
    }
    let text = format!("{:.1}", megabytes as f32 / 1024.0);
    format!("{} GB", text.strip_suffix(".0").unwrap_or(&text))
}

/// "3000" is for the same port on both sides, "8080:80" for localhost:8080 and port 80 of the machine.
pub fn read_port(text: &str) -> Option<(u16, u16)> {
    let text = text.trim();
    let (windows, machine) = text.split_once(':').unwrap_or((text, text));
    let number = |text: &str| text.trim().parse().ok().filter(|port| *port != 0);
    Some((number(windows)?, number(machine)?))
}

pub fn name_problem(name: &str) -> Option<&'static str> {
    let inside = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    let right = name.len() <= 32 && name.chars().all(inside) && !name.starts_with('-') && !name.ends_with('-');
    if !right {
        return Some("只能用小寫英文、數字和「-」，最多 32 個字，頭尾不能是「-」。");
    }
    let numbered = ["com", "lpt"].iter().filter_map(|device| name.strip_prefix(device));
    let reserved = ["con", "prn", "aux", "nul"].contains(&name)
        || numbered.into_iter().any(|rest| matches!(rest.as_bytes(), [b'0'..=b'9']));
    reserved.then_some("Windows 把這個名稱留給自己用，請換一個。")
}

pub fn user_problem(name: &str) -> Option<&'static str> {
    let inside = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-';
    let first = |c: char| c == '-' || c.is_ascii_digit();
    let right = name.len() <= 32 && name.chars().all(inside) && !name.starts_with(first);
    (!right).then_some("只能用小寫英文、數字、「_」和「-」，最多 32 個字，開頭要是英文或「_」。")
}

pub fn problem(ui: &mut Ui, text: &str) {
    let color = look(ui).bad;
    ui.add(Label::new(RichText::new(text).color(color).size(12.5)).wrap());
}

/// What programs wrote is on it.
pub fn paper(ui: &Ui) -> egui::Frame {
    let colors = look(ui);
    let edge = egui::Stroke::new(1.0_f32, colors.line);
    egui::Frame::new().fill(colors.card).stroke(edge).corner_radius(10).inner_margin(12)
}

/// `none` is what to say instead of no lines.
pub fn log_text<'a>(ui: &mut Ui, id: impl std::hash::Hash, none: &str, count: usize, line: impl Fn(usize) -> &'a str) {
    text_lines(ui, id, none, true, count, line);
}

/// `end` is whether to begin there, and to stay there when there is more.
pub fn text_lines<'a>(
    ui: &mut Ui,
    id: impl std::hash::Hash,
    none: &str,
    end: bool,
    count: usize,
    line: impl Fn(usize) -> &'a str,
) {
    paper(ui).show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        if count == 0 {
            dim(ui, none);
            return;
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        let height = ui.text_style_height(&egui::TextStyle::Monospace) + 2.0;
        let area = egui::ScrollArea::both().id_salt(id).auto_shrink(false).stick_to_bottom(end);
        area.show_rows(ui, height, count, |ui, shown| {
            for number in shown {
                let text = RichText::new(line(number)).monospace().line_height(Some(height));
                ui.add(Label::new(text).wrap_mode(TextWrapMode::Extend).selectable(true));
            }
        });
    });
}

/// For a graph of the last minutes, up to now.
pub fn points(samples: &[Sample], value: fn(&Sample) -> u32, most: u32) -> Vec<(f32, f32)> {
    let place = |at: Instant| 1.0 - at.elapsed().as_secs_f32() / SHOWN.as_secs_f32();
    let points = samples.iter().map(|sample| (place(sample.at), value(sample) as f32 / most.max(1) as f32));
    let now = samples.last().map(|sample| (1.0, value(sample) as f32 / most.max(1) as f32));
    points.chain(now).collect()
}

impl App {
    pub fn machine_page(&mut self, ui: &mut Ui, name: &str, tab: Tab) {
        self.head(ui, name);
        let machine = self.find(name).cloned();
        if tab == Tab::Logs {
            if let Some(machine) = &machine {
                self.logs(ui, machine);
            }
            return;
        }
        page(ui, &format!("{name} {tab:?}"), |ui| {
            self.news(ui, name);
            match (machine, tab) {
                (Some(machine), Tab::Overview) => self.overview(ui, &machine),
                (Some(machine), _) => self.machine_settings(ui, &machine),
                (None, _) => {}
            }
        });
    }

    /// What is being done with a machine or with vm.exe itself, and what went wrong the last time.
    pub fn news(&mut self, ui: &mut Ui, name: &str) {
        let colors = look(ui);
        if let Some(job) = self.jobs.get(name) {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(&job.text);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        dim(ui, spent(job.since.elapsed()));
                    });
                });
                if let Some(percent) = job.percent {
                    meter(ui, percent as f32 / 100.0, colors.accent);
                }
                if let Some(Work::New(new)) = job.all.iter().find(|work| matches!(work, Work::New(_))) {
                    let script = if new.script.is_empty() { "" } else { "，再執行初始化腳本" };
                    // This window goes on with the machine after QEMU.
                    let close = match job.all.last() {
                        Some(Work::New(_)) if job.all.len() == 1 => "可以關掉這個視窗，它會自己做完。",
                        Some(Work::Nodes(_)) => "然後建立叢集，做完前先不要關掉這個視窗。",
                        _ => "",
                    };
                    dim(ui, format!("下載、建立、開機{script}。{close}"));
                }
                if matches!(&job.all[..], [one] if one.goes_on_alone() && !matches!(one, Work::New(_))) {
                    dim(ui, "可以關掉這個視窗，它會自己做完。");
                }
            });
            ui.add_space(GAP);
        }
        let Some(failure) = self.failures.get(name) else { return };
        let (mut again, mut change, mut close, mut read) = (false, None, false, false);
        let kept = match failure.code.as_str() {
            "init" => Some(Kept::Init),
            "docker" => Some(Kept::Docker),
            "kubernetes" => Some(Kept::Kubernetes),
            _ => None,
        };
        let of = failure.of.clone();
        card(ui, |ui| {
            let color = if failure.again.is_empty() { colors.warn } else { colors.bad };
            ui.add(Label::new(RichText::new(&failure.text).color(color)).wrap());
            ui.horizontal(|ui| {
                if !failure.again.is_empty() {
                    again = button(ui, Kind::Plain, "再試一次").clicked();
                }
                if let Some(Work::Run(container)) = failure.again.last()
                    && button(ui, Kind::Plain, "修改").clicked()
                {
                    change = Some(container.clone());
                }
                if kept.is_some() {
                    read = button(ui, Kind::Plain, "看記錄").clicked();
                }
                close = button(ui, Kind::Quiet, "知道了").clicked();
            });
        });
        ui.add_space(GAP);
        if again && let Some(failure) = self.failures.remove(name) {
            self.start_all(name, failure.again);
        }
        if let Some(container) = change {
            self.to_run = container;
            self.page = Page::Run;
            close = true;
        }
        if close {
            self.failures.remove(name);
        }
        if read {
            self.log.kind = kept;
            self.page = Page::Machine(of.unwrap_or(name.into()), Tab::Logs);
        }
    }

    fn overview(&mut self, ui: &mut Ui, machine: &Machine) {
        let (colors, on) = (look(ui), machine.power != Power::Off);
        let samples: Vec<Sample> = self.samples.get(&machine.name).into_iter().flatten().copied().collect();
        let line_of = |value: fn(&Sample) -> u32, most: u32| points(&samples, value, most);
        let Size { cpus, memory, disk } = machine.size;
        ui.columns(3, |columns| {
            let [first, second, third] = columns else { return };
            card(first, |ui| {
                let value = if on { format!("{}%", machine.load) } else { "–".into() };
                figure(ui, "CPU", &value, &format!("{cpus} 核"));
                graph(ui, GRAPH, &line_of(|sample| sample.load, 100), colors.accent);
            });
            card(second, |ui| {
                let value = if on { gigabytes(machine.held) } else { "–".into() };
                figure(ui, "記憶體", &value, &format!("最多 {}", gigabytes(memory)));
                graph(ui, GRAPH, &line_of(|sample| sample.held, memory), colors.accent);
            });
            card(third, |ui| {
                figure(ui, "硬碟", &format!("{:.1} GB", machine.used), &format!("最多 {disk} GB"));
                let area = vec2(ui.available_width(), GRAPH);
                ui.allocate_ui_with_layout(area, Layout::left_to_right(Align::Center), |ui| {
                    ui.set_min_size(area);
                    meter(ui, machine.used as f32 / disk.max(1) as f32, colors.accent);
                });
            });
        });
        if on {
            ui.request_repaint_after(Duration::from_secs(1));
        }
        if machine.resized {
            dim(ui, "CPU 或記憶體改過了，下次開機才生效。");
        }
        if machine.init == "unfinished" && !self.jobs.contains_key(&machine.name) {
            ui.add_space(GAP);
            card(ui, |ui| {
                row(ui, "初始化腳本沒有做完", &machine.script, |ui| {
                    if button(ui, Kind::Plain, "重跑").clicked() {
                        self.start(&machine.name, Work::Init(String::new()));
                    }
                });
            });
        }

        title(ui, "從 Windows 使用");
        card(ui, |ui| self.ways(ui, machine, on));
        title(ui, "連接埠");
        card(ui, |ui| self.ports(ui, machine, on));
    }

    fn ways(&mut self, ui: &mut Ui, machine: &Machine, on: bool) {
        let drive = if machine.drive.is_empty() {
            "開機後會出現在檔案總管。".into()
        } else {
            format!("{} 就是這台的硬碟。", machine.drive)
        };
        row(ui, "檔案", &drive, |ui| {
            ui.add_enabled_ui(!machine.drive.is_empty(), |ui| {
                if button_with(ui, Kind::Plain, icon::FOLDER, "開啟家目錄").clicked() {
                    host::open(&format!("{}\\home\\{}", machine.drive, machine.user));
                }
            });
        });
        line(ui);
        let ssh = format!("ssh vm-{}", machine.name);
        row(ui, "SSH", &ssh, |ui| {
            self.copy_button(ui, &ssh);
        });
        if let Some(editor) = &self.editor {
            line(ui);
            row(ui, "VS Code", "用 Remote - SSH 擴充套件開家目錄。", |ui| {
                ui.add_enabled_ui(on && machine.power != Power::Starting, |ui| {
                    if button(ui, Kind::Plain, "開啟").clicked() {
                        host::open_in_editor(editor, machine);
                    }
                });
            });
        }
    }

    fn ports(&mut self, ui: &mut Ui, machine: &Machine, on: bool) {
        let busy = self.jobs.contains_key(&machine.name);
        for port in &machine.ports {
            self.port_row(ui, machine, port, on, busy);
            line(ui);
        }
        if machine.ports.is_empty() {
            dim(ui, "VM 裡的程式開始監聽後，會自動出現在這裡，用 Windows 的 localhost 就連得到。");
        }
        ui.horizontal(|ui| {
            let typed = field(ui, &mut self.port, "3000 或 8080:80", 180.0, "要新增的連接埠");
            let wanted = read_port(&self.port);
            let entered = typed.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            ui.add_enabled_ui(wanted.is_some() && !busy, |ui| {
                let clicked = button(ui, Kind::Plain, "新增").clicked();
                if (clicked || entered && ui.is_enabled())
                    && let Some((windows, to)) = wanted
                {
                    self.port.clear();
                    self.start(&machine.name, Work::AddPort(windows, to));
                }
            });
            dim(ui, "左邊是 Windows 的，右邊是 VM 的。");
        });
    }

    fn port_row(&mut self, ui: &mut Ui, machine: &Machine, port: &Port, on: bool, busy: bool) {
        let address = format!("localhost:{}", port.windows);
        let to = if port.windows == port.machine { String::new() } else { format!("到 VM 的 {}。", port.machine) };
        let instead = machine.ports.iter().find(|its| its.machine == port.machine && its.problem.is_empty());
        let about = match port.problem.as_str() {
            "" if port.added => format!("{to}自己加的。"),
            "" => format!("{to}自動。"),
            "in use or reserved on Windows" => {
                let has = |other: &&Machine| {
                    other.ports.iter().any(|its| its.windows == port.windows && its.problem.is_empty())
                };
                let owner = self.machines.iter().flatten().find(has).map_or("Windows 的程式", |other| &other.name);
                match instead {
                    Some(its) => format!("{owner} 已經在用這個號碼，這台用 localhost:{}。", its.windows),
                    None => format!("{owner} 已經在用這個號碼，請換一個。"),
                }
            }
            other => other.into(),
        };
        row(ui, &address, &about, |ui| {
            if port.added {
                ui.add_enabled_ui(!busy, |ui| {
                    if icon_button(ui, icon::DELETE, &format!("移除 {address}")).clicked() {
                        self.start(&machine.name, Work::RemovePort(port.windows));
                    }
                });
            }
            if !port.problem.is_empty() && instead.is_none() {
                let free = port.windows.wrapping_add(10000).max(1024);
                ui.add_enabled_ui(!busy, |ui| {
                    if button(ui, Kind::Plain, &format!("改用 {free}")).clicked() {
                        self.start(&machine.name, Work::AddPort(free, port.machine));
                    }
                });
            }
            if on && port.problem.is_empty() && icon_button(ui, icon::WEB, &format!("用瀏覽器開啟 {address}")).clicked()
            {
                host::open(&format!("http://{address}"));
            }
        });
    }

    fn logs(&mut self, ui: &mut Ui, machine: &Machine) {
        let first = if machine.init.is_empty() { Kept::Boot } else { Kept::Init };
        let mut kind = self.log.kind.unwrap_or(first);
        let file = |kind: Kept| machine.folder.join(kind.file());
        egui::Frame::new().inner_margin(egui::Margin { left: 28, right: 28, top: 4, bottom: 20 }).show(ui, |ui| {
            ui.horizontal(|ui| {
                if choice(ui, &KEPT, &mut kind) {
                    self.log.kind = Some(kind);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_enabled_ui(!self.log.lines.is_empty(), |ui| {
                        if button(ui, Kind::Plain, "用記事本開啟").clicked() {
                            host::open_as_text(&file(kind));
                        }
                        if button_with(ui, Kind::Plain, icon::COPY, "全部複製").clicked() {
                            ui.copy_text(self.log.text.clone());
                        }
                    });
                });
            });
            self.log.follow(file(kind));
            log_text(ui, file(kind), NO_LOG, self.log.lines.len(), |number| self.log.line(number));
        });
        ui.request_repaint_after(Duration::from_secs(1));
    }

    pub fn copy_button(&mut self, ui: &mut Ui, what: &str) {
        let copied = self.copied.as_ref().is_some_and(|(text, at)| text == what && at.elapsed().as_secs() < 2);
        if button_with(ui, Kind::Plain, icon::COPY, if copied { "已複製" } else { "複製指令" }).clicked() {
            ui.copy_text(what.into());
            self.copied = Some((what.into(), Instant::now()));
        }
    }

    fn machine_settings(&mut self, ui: &mut Ui, machine: &Machine) {
        let (name, busy) = (&machine.name, self.jobs.contains_key(&machine.name));
        title(ui, "規格");
        let mut size = match &self.size {
            Some((of, size)) if of == name => *size,
            _ => machine.size,
        };
        card(ui, |ui| {
            sizes(ui, &mut size, machine.size.disk, self.cpus, self.memory);
            line(ui);
            let on = machine.power != Power::Off;
            let slow = (size.cpus, size.memory) != (machine.size.cpus, machine.size.memory);
            let about = match () {
                _ if size.disk != machine.size.disk && slow && on => {
                    "硬碟馬上變大，之後不能縮小；CPU 和記憶體下次開機才生效。"
                }
                _ if size.disk != machine.size.disk => "硬碟加大後不能再縮小。",
                _ if slow && on => "下次開機才生效。",
                _ => "改完按「套用」。",
            };
            ui.horizontal(|ui| {
                dim(ui, about);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_enabled_ui(size != machine.size && !busy, |ui| {
                        if button(ui, Kind::Main, "套用").clicked() {
                            self.start(name, Work::Resize(size));
                        }
                        if button(ui, Kind::Quiet, "還原").clicked() {
                            size = machine.size;
                        }
                    });
                });
            });
        });
        self.size = (size != machine.size).then(|| (name.clone(), size));

        title(ui, "初始化腳本");
        card(ui, |ui| {
            let (what, about) = match machine.init.as_str() {
                "" => ("還沒有腳本", "選一個 bash 腳本，在這台裡面執行來設定環境。"),
                "running" => ("正在執行", machine.script.as_str()),
                "unfinished" => ("沒有做完", machine.script.as_str()),
                _ => ("已經做完", machine.script.as_str()),
            };
            row(ui, what, about, |ui| {
                ui.add_enabled_ui(!busy && machine.init != "running", |ui| {
                    let text = if machine.init.is_empty() { "選擇腳本…" } else { "換一個…" };
                    if button(ui, Kind::Plain, text).clicked() {
                        (self.pick)(Pick::ScriptFor(name.clone()));
                    }
                    if !machine.init.is_empty() && button(ui, Kind::Plain, "重跑").clicked() {
                        self.start(name, Work::Init(String::new()));
                    }
                });
            });
        });

        title(ui, "Docker");
        card(ui, |ui| self.docker_switch(ui, machine, busy));

        title(ui, "Kubernetes");
        card(ui, |ui| self.kube_switch(ui, machine, busy));

        title(ui, "刪除");
        card(ui, |ui| {
            row(ui, "刪除這台虛擬機", "裡面所有的檔案都會一起刪掉。", |ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    if button(ui, Kind::Danger, "刪除…").clicked() {
                        self.question = Some(Question::Delete(name.clone()));
                    }
                });
            });
        });
    }

    pub fn new_page(&mut self, ui: &mut Ui) {
        heading(ui, "新增虛擬機");
        let taken = self.is_taken(&self.new.name).then_some("已經有這個名稱了。");
        let name_wrong = taken.or_else(|| name_problem(&self.new.name));
        let user_wrong = user_problem(&self.new.user);
        let bar = egui::Frame::new().fill(look(ui).window).inner_margin(egui::Margin::symmetric(28, 14));
        egui::Panel::bottom("make").frame(bar).show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(name_wrong.is_none() && user_wrong.is_none(), |ui| {
                    if button(ui, Kind::Main, "建立").clicked() {
                        self.make();
                    }
                });
                if button(ui, Kind::Plain, "取消").clicked() {
                    self.page = Page::Empty;
                    self.leave();
                }
                if self.about.as_ref().is_some_and(|about| about.qemu.is_empty()) {
                    dim(ui, format!("會一起下載執行虛擬機的 QEMU，{QEMU} MB。要用自己的，先到「設定」選。"));
                }
            });
        });
        page(ui, "new", |ui| {
            title(ui, "系統");
            ui.spacing_mut().item_spacing = vec2(GAP, GAP);
            let width = (ui.available_width() - 2.0 * GAP) / 3.0;
            for some in SYSTEMS.chunks(3) {
                ui.horizontal(|ui| {
                    for (system, name, megabytes) in some {
                        let about = format!("下載 {megabytes} MB");
                        if tile(ui, vec2(width, 60.0), name, &about, self.new.system == *system).clicked() {
                            self.new.system = system;
                        }
                    }
                });
            }

            title(ui, "名稱");
            let free = self.free_name();
            card(ui, |ui| {
                row(ui, "虛擬機的名稱", "建立後不能改。", |ui| {
                    field(ui, &mut self.new.name, &free, 240.0, "虛擬機的名稱");
                });
                if let Some(wrong) = name_wrong {
                    problem(ui, wrong);
                }
                line(ui);
                row(ui, "Linux 的使用者名稱", "sudo 不用密碼，建立後不能改。", |ui| {
                    field(ui, &mut self.new.user, USER, 240.0, "Linux 的使用者名稱");
                });
                if let Some(wrong) = user_wrong {
                    problem(ui, wrong);
                }
            });

            title(ui, "規格");
            card(ui, |ui| sizes(ui, &mut self.new.size, LEAST_DISK, self.cpus, self.memory));

            title(ui, "初始化腳本");
            card(ui, |ui| {
                let chosen = !self.new.script.is_empty();
                let about = if chosen {
                    self.new.script.clone()
                } else {
                    "建立後執行，用來安裝工具、設定環境。".into()
                };
                row(ui, if chosen { "建立後執行" } else { "不執行（選填）" }, &about, |ui| {
                    if button(ui, Kind::Plain, "選擇腳本…").clicked() {
                        (self.pick)(Pick::ScriptForNew);
                    }
                    if chosen && button(ui, Kind::Quiet, "移除").clicked() {
                        self.new.script.clear();
                    }
                });
            });
        });
    }

    fn leave(&mut self) {
        if let Some(first) = self.machines.iter().flatten().next() {
            self.page = Page::Machine(first.name.clone(), Tab::Overview);
        }
    }

    pub fn settings_page(&mut self, ui: &mut Ui) {
        heading(ui, "設定");
        page(ui, "settings", |ui| {
            self.news(ui, ITSELF);
            title(ui, "視窗");
            card(ui, |ui| {
                let (name, about) = (
                    "關掉視窗後留在系統匣",
                    "點圖示打開視窗，按右鍵可以開機、關機或結束。沒看到圖示時，它在工作列的「^」裡，或要到 Windows 設定的「個人化 › 工作列」打開。",
                );
                row(ui, name, about, |ui| {
                    if switch(ui, self.stays, name).clicked() {
                        self.stay(!self.stays);
                    }
                });
            });
            let busy = self.jobs.contains_key(ITSELF);
            let Some(about) = self.about.clone() else {
                let text = self.trouble.as_deref().unwrap_or("正在讀取…");
                ui.label(text);
                return;
            };
            title(ui, "QEMU");
            card(ui, |ui| {
                let there = !about.qemu.is_empty();
                let text = if there {
                    about.qemu.as_str()
                } else {
                    "還沒有。它是執行虛擬機的程式，第一次用到時會下載。"
                };
                row(ui, "執行虛擬機的程式", text, |ui| {
                    ui.add_enabled_ui(!busy, |ui| {
                        if !there && button(ui, Kind::Main, "下載").clicked() {
                            self.start(ITSELF, Work::Qemu(String::new()));
                        }
                    });
                });
                line(ui);
                row(ui, "用自己的 QEMU", "選 QEMU 的資料夾，或從發行版下載的 zip。", |ui| {
                    ui.add_enabled_ui(!busy, |ui| {
                        if button(ui, Kind::Plain, "選擇 zip…").clicked() {
                            (self.pick)(Pick::QemuZip);
                        }
                        if button(ui, Kind::Plain, "選擇資料夾…").clicked() {
                            (self.pick)(Pick::QemuFolder);
                        }
                    });
                });
            });

            title(ui, "更新");
            card(ui, |ui| {
                let text = match () {
                    _ if self.is_updated() => "新版已經裝好，重新打開這個視窗就會用新版。開著的虛擬機要重新開機。",
                    _ if self.newest => "已經是最新版。",
                    _ => "",
                };
                row(ui, &format!("版本 {}", about.version), text, |ui| {
                    if self.is_updated() {
                        if button(ui, Kind::Main, "重新打開").clicked() {
                            self.reopen(ui);
                        }
                        return;
                    }
                    ui.add_enabled_ui(!busy, |ui| {
                        if button(ui, Kind::Plain, "檢查更新").clicked() {
                            self.start(ITSELF, Work::Update);
                        }
                    });
                });
                line(ui);
                row(ui, "自動更新", "有虛擬機開著時，每天檢查一次。", |ui| {
                    ui.add_enabled_ui(!busy, |ui| {
                        if switch(ui, about.updates, "自動更新").clicked() {
                            self.start(ITSELF, Work::Updates(!about.updates));
                        }
                    });
                });
            });
        });
    }

    fn reopen(&self, ui: &Ui) {
        if host::open_again(INSTEAD).is_ok() {
            ui.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

pub fn heading(ui: &mut Ui, text: &str) {
    let margin = egui::Margin { left: 28, right: 28, top: 20, bottom: 0 };
    egui::Frame::new().inner_margin(margin).show(ui, |ui| ui.heading(text));
}

/// A name, a big number, and what it is compared with.
pub fn figure(ui: &mut Ui, name: &str, value: &str, about: &str) {
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 20.0), Layout::left_to_right(Align::Center), |ui| {
        dim(ui, name);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| dim(ui, about));
    });
    ui.label(RichText::new(value).family(look::bold()).size(22.0));
}

fn spent(time: Duration) -> String {
    match time.as_secs() {
        seconds @ ..60 => format!("{seconds} 秒"),
        seconds => format!("{} 分 {} 秒", seconds / 60, seconds % 60),
    }
}

/// The CPUs, the memory and the disk of a machine. The disk can only grow.
pub fn sizes(ui: &mut Ui, size: &mut Size, least_disk: u32, all_cpus: u32, all_memory: u32) {
    let memory = gigabytes(size.memory);
    let most_memory = (all_memory / 512 * 512).max(LEAST_MEMORY).max(size.memory);
    let about = format!("這台電腦有 {all_cpus} 核。");
    row(ui, "CPU", &about, |ui| {
        let most = all_cpus.max(size.cpus);
        slide(ui, "CPU", format!("{} 核", size.cpus), Slider::new(&mut size.cpus, 1..=most));
    });
    line(ui);
    let about = format!("這台電腦有 {}。", gigabytes(all_memory));
    row(ui, "記憶體", &about, |ui| {
        slide(ui, "記憶體", memory, Slider::new(&mut size.memory, LEAST_MEMORY..=most_memory).step_by(512.0));
    });
    line(ui);
    row(ui, "硬碟", "用到多少才佔多少。只能加大。", |ui| {
        let (text, most) = (format!("{} GB", size.disk), LARGEST_DISK.max(least_disk));
        slide(ui, "硬碟", text, Slider::new(&mut size.disk, least_disk..=most).logarithmic(true));
    });
}

pub fn slide(ui: &mut Ui, name: &str, value: String, slider: Slider) {
    ui.allocate_ui_with_layout(vec2(72.0, look::HEIGHT), Layout::right_to_left(Align::Center), |ui| {
        ui.set_width(72.0);
        ui.label(value);
    });
    ui.spacing_mut().slider_width = 220.0;
    ui.spacing_mut().interact_size.y = 20.0;
    let response = ui.add(slider.show_value(false));
    let name = name.to_string();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Slider, true, &name));
}
