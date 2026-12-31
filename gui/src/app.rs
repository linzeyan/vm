//! What the window knows, and what happens when the user wants something.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use egui::{Align, Color32, Layout, Panel, RichText, Ui, vec2};

use crate::host::{
    self, About, Computer, Host, ITSELF, Machine, Message, New, Notice, Power, SYSTEMS, Size, Work, system_name,
};
use crate::look::{self, GAP, Kind, button, button_with, dim, entry, icon, icon_button, look};
use crate::pages::{Log, gigabytes};

#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    /// There is no machine to show.
    Empty,
    Machine(String, Tab),
    New,
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tab {
    Overview,
    Logs,
    Settings,
}

const TABS: [(Tab, &str); 3] = [(Tab::Overview, "總覽"), (Tab::Logs, "記錄"), (Tab::Settings, "設定")];

/// What is being done with a machine, or with vm.exe itself.
pub struct Job {
    pub all: Vec<Work>,
    pub text: String,
    pub percent: Option<u64>,
    pub since: Instant,
    warning: Option<String>,
}

/// What went wrong the last time.
pub struct Failure {
    pub text: String,
    pub again: Vec<Work>,
    pub code: String,
}

/// A file or folder that the user is asked for.
#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    ScriptForNew,
    ScriptFor(String),
    QemuFolder,
    QemuZip,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Question {
    Delete(String),
    Cut(String),
}

/// How much of the computer a machine used, for the graphs.
#[derive(Clone, Copy)]
pub struct Sample {
    pub at: Instant,
    pub load: u32,
    pub held: u32,
}

pub const SHOWN: Duration = Duration::from_secs(120);

pub struct App {
    pub host: Host,
    from: Receiver<Message>,
    picked: Receiver<(Pick, PathBuf)>,
    /// Asks the user for a file or folder, and tells `picked` about it.
    pub pick: Box<dyn Fn(Pick)>,
    /// None until vm.exe has answered.
    pub machines: Option<Vec<Machine>>,
    /// Why there is no news from vm.exe.
    pub trouble: Option<String>,
    pub about: Option<About>,
    /// The version of vm.exe when this window was opened.
    pub first_version: Option<String>,
    /// Whether vm.exe just found that there is no newer version.
    pub newest: bool,
    pub jobs: BTreeMap<String, Job>,
    pub failures: BTreeMap<String, Failure>,
    pub page: Page,
    pub new: New,
    /// The size that the user is thinking about, and for which machine.
    pub size: Option<(String, Size)>,
    pub port: String,
    pub question: Option<Question>,
    pub samples: BTreeMap<String, VecDeque<Sample>>,
    pub log: Log,
    pub editor: Option<PathBuf>,
    pub copied: Option<(String, Instant)>,
    pub cpus: u32,
    pub memory: u32,
    pub computer: Computer,
    looked: Option<Instant>,
}

impl App {
    pub fn new(
        host: Host,
        from: Receiver<Message>,
        pick: Box<dyn Fn(Pick)>,
        picked: Receiver<(Pick, PathBuf)>,
    ) -> Self {
        host.watch();
        host.learn_about();
        Self {
            host,
            from,
            picked,
            pick,
            machines: None,
            trouble: None,
            about: None,
            first_version: None,
            newest: false,
            jobs: BTreeMap::new(),
            failures: BTreeMap::new(),
            page: Page::Empty,
            new: blank(),
            size: None,
            port: String::new(),
            question: None,
            samples: BTreeMap::new(),
            log: Log::default(),
            editor: host::editor(),
            copied: None,
            cpus: host::all_cpus(),
            memory: host::all_memory(),
            computer: Computer::default(),
            looked: None,
        }
    }

    pub fn find(&self, name: &str) -> Option<&Machine> {
        self.machines.iter().flatten().find(|machine| machine.name == name)
    }

    /// What became known since the last time.
    pub fn hear(&mut self) {
        while let Ok(message) = self.from.try_recv() {
            match message {
                Message::Machines(Ok(machines)) => self.see(machines),
                Message::Machines(Err(why)) => self.trouble = Some(why),
                Message::About(about) => {
                    if let Some(about) = &about {
                        self.first_version.get_or_insert_with(|| about.version.clone());
                    }
                    self.about = about;
                }
                Message::Working(machine, notice) => self.working(&machine, notice),
                Message::Done(machine, done) => self.done(machine, done),
            }
        }
        while let Ok((pick, path)) = self.picked.try_recv() {
            let path = path.to_string_lossy().into_owned();
            match pick {
                Pick::ScriptForNew => self.new.script = path,
                Pick::ScriptFor(machine) => self.start(&machine, Work::Init(path)),
                Pick::QemuFolder | Pick::QemuZip => self.start(ITSELF, Work::Qemu(path)),
            }
        }
    }

    fn see(&mut self, machines: Vec<Machine>) {
        self.trouble = None;
        let now = Instant::now();
        for machine in &machines {
            let samples = self.samples.entry(machine.name.clone()).or_default();
            if machine.power == Power::Off {
                samples.clear();
                continue;
            }
            samples.push_back(Sample { at: now, load: machine.load, held: machine.held });
            // One that is older stays, for the left end of the line.
            while samples.get(1).is_some_and(|second| now - second.at > SHOWN) {
                samples.pop_front();
            }
        }
        self.samples.retain(|name, _| machines.iter().any(|machine| machine.name == *name));
        self.machines = Some(machines);
        self.stay_on_a_page();
    }

    /// Leaves the page of a machine that is gone, and shows the first machine if there is nothing else to show.
    fn stay_on_a_page(&mut self) {
        let gone = match &self.page {
            Page::Machine(name, _) => self.find(name).is_none() && !self.jobs.contains_key(name),
            Page::Empty => true,
            Page::New | Page::Settings => false,
        };
        if gone && self.machines.is_some() {
            let first = self.machines.iter().flatten().next().map(|machine| machine.name.clone());
            self.page = first.map_or(Page::Empty, |name| Page::Machine(name, Tab::Overview));
        }
    }

    fn working(&mut self, machine: &str, notice: Notice) {
        let Some(job) = self.jobs.get_mut(machine) else { return };
        let Some(text) = notice.say(machine) else { return };
        if notice.is_warning() {
            job.warning = Some(text);
            return;
        }
        job.percent = notice.percent;
        job.text = text;
    }

    fn done(&mut self, machine: String, done: Result<(), Notice>) {
        let Some(job) = self.jobs.remove(&machine) else { return };
        if machine == ITSELF {
            self.newest = done.is_ok() && job.all == [Work::Update];
        }
        if machine == ITSELF || job.all.iter().any(|work| matches!(work, Work::Qemu(_))) {
            self.host.learn_about();
        }
        let failure = match done {
            Ok(()) => job.warning.map(|text| Failure { text, again: Vec::new(), code: String::new() }),
            Err(notice) => {
                let text = notice.say(&machine).unwrap_or_default();
                let made = self.find(&machine).is_some();
                // A machine that is there cannot be made again.
                let again = job.all.into_iter().filter(|work| !(made && matches!(work, Work::New(_)))).collect();
                Some(Failure { text, again, code: notice.code })
            }
        };
        if let Some(failure) = failure {
            self.failures.insert(machine, failure);
        }
        self.stay_on_a_page();
    }

    pub fn start(&mut self, machine: &str, work: Work) {
        self.start_all(machine, vec![work]);
    }

    pub fn start_all(&mut self, machine: &str, mut all: Vec<Work>) {
        if self.jobs.contains_key(machine) || all.is_empty() {
            return;
        }
        let lacks_qemu = self.about.as_ref().is_some_and(|about| about.qemu.is_empty());
        if lacks_qemu && all[0].runs() {
            all.insert(0, Work::Qemu(String::new()));
        }
        self.failures.remove(machine);
        if machine == ITSELF {
            self.newest = false;
        }
        self.host.work(machine, all.clone());
        let text = all[0].begin().into();
        let job = Job { all, text, percent: None, since: Instant::now(), warning: None };
        self.jobs.insert(machine.into(), job);
    }

    /// The name that a new machine gets if the user does not type one.
    pub fn free_name(&self) -> String {
        let system = self.new.system;
        let names = std::iter::once(system.into()).chain((2..).map(|number| format!("{system}-{number}")));
        names.into_iter().find(|name| !self.is_taken(name)).unwrap_or_default()
    }

    pub fn is_taken(&self, name: &str) -> bool {
        self.find(name).is_some() || self.jobs.contains_key(name)
    }

    /// Makes the machine that the user described.
    pub fn make(&mut self) {
        let mut new = std::mem::replace(&mut self.new, blank());
        if new.name.is_empty() {
            self.new.system = new.system;
            new.name = self.free_name();
            self.new.system = blank().system;
        }
        if new.user.is_empty() {
            new.user = USER.into();
        }
        let name = new.name.clone();
        self.start(&name, Work::New(new));
        self.page = Page::Machine(name, Tab::Overview);
    }

    /// The systems of the machines that are being made and not in the list yet, by the name of the machine.
    fn coming(&self) -> Vec<(String, &'static str)> {
        let coming = self.jobs.iter().filter(|(name, _)| self.find(name).is_none());
        let system = |job: &Job| {
            job.all.iter().find_map(|work| match work {
                Work::New(new) => Some(new.system),
                _ => None,
            })
        };
        coming.filter_map(|(name, job)| Some((name.clone(), system(job)?))).collect()
    }

    /// In a word or two, and the colour of its dot. Without a colour it is off.
    pub fn state(&self, name: &str, look: &look::Look) -> (String, Option<Color32>) {
        if let Some(job) = self.jobs.get(name) {
            let percent = job.percent.map(|percent| format!(" {percent}%")).unwrap_or_default();
            return (format!("{}{percent}", job.text.trim_end_matches('…')), Some(look.accent));
        }
        match self.find(name) {
            Some(machine) if machine.power == Power::Full => ("C 槽滿了，暫停中".into(), Some(look.warn)),
            Some(machine) if machine.init == "running" => ("正在執行初始化腳本".into(), Some(look.accent)),
            Some(machine) if machine.power == Power::On => ("執行中".into(), Some(look.good)),
            _ => ("已關機".into(), None),
        }
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        self.hear();
        self.look_at_computer(ui);
        let colors = look(ui);
        let side = egui::Frame::new().fill(colors.side).inner_margin(egui::Margin::symmetric(10, 12));
        Panel::left("machines").exact_size(248.0).resizable(false).show_separator_line(false).frame(side).show_inside(
            ui,
            |ui| {
                self.side(ui);
            },
        );
        let main = egui::Frame::new().fill(colors.window);
        egui::CentralPanel::default().frame(main).show_inside(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(GAP, GAP);
            match self.page.clone() {
                Page::Empty => self.empty_page(ui),
                Page::Machine(name, tab) => self.machine_page(ui, &name, tab),
                Page::New => self.new_page(ui),
                Page::Settings => self.settings_page(ui),
            }
        });
        self.ask(ui);
        if !self.jobs.is_empty() || self.copied.is_some() {
            ui.request_repaint_after(Duration::from_secs(1));
        }
    }

    fn look_at_computer(&mut self, ui: &Ui) {
        const PAUSE: Duration = Duration::from_secs(2);
        let waited = self.looked.map_or(PAUSE, |looked| looked.elapsed());
        if waited >= PAUSE {
            self.looked = Some(Instant::now());
            let machine = self.machines.iter().flatten().next().map(|machine| machine.folder.clone());
            self.computer.look(&machine.or_else(std::env::home_dir).unwrap_or_default());
        }
        ui.request_repaint_after(PAUSE.saturating_sub(waited).max(Duration::from_millis(100)));
    }

    /// What the machines share with everything else on Windows.
    fn shared(&self, ui: &mut Ui) {
        let (colors, Computer { load, memory, disk, drive, .. }) = (look(ui), &self.computer);
        let value = load.map_or("–".into(), |load| format!("{load}%"));
        look::gauge(ui, "這台電腦的 CPU", &value, load.unwrap_or(0) as f32 / 100.0, colors.accent);
        let little = [memory.free < memory.all / 10, disk.free < 5 * 1024];
        for ((name, room), little) in [("記憶體", memory), (&format!("{drive} 槽"), disk)].into_iter().zip(little) {
            if room.all > 0 {
                let part = 1.0 - room.free as f32 / room.all as f32;
                let value = format!("剩 {}，共 {}", gigabytes(room.free), gigabytes(room.all));
                look::gauge(ui, name, &value, part, if little { colors.warn } else { colors.accent });
            }
        }
    }

    fn side(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            ui.label(RichText::new("虛擬機").family(look::bold()).size(15.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icon_button(ui, icon::ADD, "新增虛擬機").clicked() {
                    self.page = Page::New;
                }
            });
        });
        ui.add_space(4.0);
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            if entry(ui, "設定", "", None, self.page == Page::Settings).clicked() {
                self.page = Page::Settings;
            }
            let news = self.jobs.contains_key(ITSELF) || self.is_updated();
            if news {
                let text = if self.is_updated() { "新版已經裝好" } else { "正在處理 vm.exe 或 QEMU" };
                dim(ui, format!("   {text}"));
            }
            ui.add_space(GAP);
            let size = vec2(ui.available_width(), 3.0 * (look::GAUGE + 2.0));
            ui.allocate_ui_with_layout(size, Layout::top_down(Align::Min), |ui| self.shared(ui));
            ui.add_space(GAP);
            let rest = ui.available_size();
            ui.allocate_ui_with_layout(rest, Layout::top_down(Align::Min), |ui| {
                egui::ScrollArea::vertical().id_salt("list").auto_shrink(false).show(ui, |ui| self.list(ui));
            });
        });
    }

    fn list(&mut self, ui: &mut Ui) {
        let there = self.machines.iter().flatten().map(|machine| (machine.name.clone(), machine.system.clone()));
        let coming = self.coming().into_iter().map(|(name, system)| (name, system.to_string()));
        let all: Vec<_> = there.chain(coming).collect();
        for (name, system) in all {
            let (state, color) = self.state(&name, look(ui));
            let open = match &self.page {
                Page::Machine(shown, tab) if *shown == name => Some(*tab),
                _ => None,
            };
            let about =
                if self.jobs.contains_key(&name) { state } else { format!("{} · {state}", system_name(&system)) };
            if entry(ui, &name, &about, Some(color), false).clicked() && open.is_none() {
                self.page = Page::Machine(name.clone(), Tab::Overview);
            }
            let Some(tab) = open.filter(|_| self.find(&name).is_some()) else { continue };
            ui.indent(&name, |ui| {
                for (this, text) in TABS {
                    if entry(ui, text, "", None, this == tab).clicked() {
                        self.page = Page::Machine(name.clone(), this);
                    }
                }
            });
            ui.add_space(4.0);
        }
    }

    /// Whether vm.exe is newer than what this window was opened with.
    pub fn is_updated(&self) -> bool {
        let now = self.about.as_ref().map(|about| &about.version);
        now.is_some() && self.first_version.as_ref() != now
    }

    fn empty_page(&mut self, ui: &mut Ui) {
        if self.machines.is_none() && self.trouble.is_none() {
            return;
        }
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.32).max(20.0));
            if let Some(trouble) = &self.trouble {
                ui.heading("沒辦法使用虛擬機");
                ui.label(trouble);
                return;
            }
            ui.heading("還沒有虛擬機");
            ui.label("選一個 Linux 就能開始，不用安裝，也不用管理員權限。");
            ui.add_space(GAP);
            if button(ui, Kind::Main, "新增虛擬機").clicked() {
                self.page = Page::New;
            }
        });
    }

    fn ask(&mut self, ui: &mut Ui) {
        let Some(question) = self.question.clone() else { return };
        let (heading, text, yes) = match &question {
            Question::Delete(name) => (format!("要刪除 {name} 嗎？"), "裡面所有的檔案都會一起刪掉，救不回來。", "刪除"),
            Question::Cut(name) => {
                (format!("要強制關機 {name} 嗎？"), "就像直接拔掉電源，還沒存的檔案會不見。", "強制關機")
            }
        };
        let mut answer = None;
        let shown = egui::Modal::new("question".into()).frame(egui::Frame::popup(ui.style()).inner_margin(20)).show(
            ui.ctx(),
            |ui| {
                ui.set_width(380.0);
                ui.spacing_mut().item_spacing.y = GAP;
                ui.label(RichText::new(heading).family(look::bold()).size(17.0));
                ui.label(text);
                ui.add_space(GAP);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, Kind::Danger, yes).clicked() {
                        answer = Some(true);
                    }
                    if button(ui, Kind::Plain, "取消").clicked() {
                        answer = Some(false);
                    }
                });
            },
        );
        if shown.should_close() {
            answer = answer.or(Some(false));
        }
        let Some(sure) = answer else { return };
        self.question = None;
        match question {
            Question::Delete(name) if sure => self.start(&name, Work::Delete),
            Question::Cut(name) if sure => self.start(&name, Work::Cut),
            _ => {}
        }
    }

    pub fn head(&mut self, ui: &mut Ui, name: &str) {
        let colors = look(ui);
        let (state, color) = self.state(name, colors);
        let machine = self.find(name).cloned();
        let busy = self.jobs.contains_key(name);
        egui::Frame::new().inner_margin(egui::Margin { left: 28, right: 28, top: 20, bottom: 8 }).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading(name);
                ui.add_space(4.0);
                look::chip(ui, &state, color);
                let Some(machine) = machine else { return };
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| self.actions(ui, &machine, busy));
            });
        });
    }

    fn actions(&mut self, ui: &mut Ui, machine: &Machine, busy: bool) {
        let (name, on) = (machine.name.clone(), machine.power != Power::Off);
        let more = icon_button(ui, icon::MORE, "更多");
        egui::Popup::menu(&more).show(|ui| {
            ui.set_min_width(180.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add_enabled_ui(on, |ui| {
                if button_with(ui, Kind::Quiet, icon::POWER, "強制關機…").clicked() {
                    self.question = Some(Question::Cut(name.clone()));
                    ui.close();
                }
            });
            ui.add_enabled_ui(!busy, |ui| {
                if button_with(ui, Kind::Quiet, icon::DELETE, "刪除…").clicked() {
                    self.question = Some(Question::Delete(name.clone()));
                    ui.close();
                }
            });
        });
        let (text, work) = if on { ("關機", Work::Stop) } else { ("開機", Work::Start) };
        let kind = if on { Kind::Plain } else { Kind::Main };
        ui.add_enabled_ui(!busy, |ui| {
            if button_with(ui, kind, icon::POWER, text).clicked() {
                self.start(&name, work);
            }
        });
        if on
            && button_with(ui, Kind::Main, icon::SHELL, "開啟終端機").clicked()
            && let Err(why) = host::open_shell(&self.host.program, &name)
        {
            let text = format!("沒辦法開啟終端機：{why}");
            self.failures.insert(name, Failure { text, again: Vec::new(), code: String::new() });
        }
    }
}

pub const USER: &str = "dev";

pub fn blank() -> New {
    let size = Size { cpus: 2, memory: 2048, disk: 20 };
    New { system: SYSTEMS[0].0, name: String::new(), user: String::new(), size, script: String::new() }
}
