//! vm.exe, which does the work. It is asked in threads, and the window hears of it by messages.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::Duration;

use egui::Context;
use serde_json::Value;

/// What vm.exe calls a system, its name, and how many MB have to be downloaded for the first machine with it.
pub const SYSTEMS: [(&str, &str, u32); 9] = [
    ("ubuntu", "Ubuntu 24.04", 240),
    ("ubuntu26", "Ubuntu 26.04", 400),
    ("debian", "Debian 13", 330),
    ("fedora", "Fedora 45", 580),
    ("arch", "Arch Linux", 550),
    ("alpine", "Alpine 3.24", 180),
    ("rocky", "Rocky Linux 10", 570),
    ("alma", "AlmaLinux 10", 520),
    ("opensuse", "openSUSE Leap 16.1", 340),
];

pub fn system_name(system: &str) -> &str {
    SYSTEMS.iter().find(|(id, ..)| *id == system).map_or(system, |(_, name, _)| name)
}

/// In the place of the name of a machine, for what is done to vm.exe itself.
pub const ITSELF: &str = "";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Power {
    Off,
    On,
    /// It waits until Windows has space on its disk.
    Full,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    pub cpus: u32,
    /// In MB.
    pub memory: u32,
    /// In GB.
    pub disk: u32,
}

impl Size {
    fn args(&self) -> [String; 6] {
        let Self { cpus, memory, disk } = self;
        ["--cpu".into(), cpus.to_string(), "--mem".into(), format!("{memory}M"), "--disk".into(), format!("{disk}G")]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Machine {
    pub name: String,
    pub system: String,
    pub power: Power,
    pub size: Size,
    /// How long its disk file is, in GB.
    pub used: f64,
    /// The drive that it is for Windows, or nothing.
    pub drive: String,
    /// Whether it gets its new CPUs or memory when it starts again.
    pub resized: bool,
    /// How far its init script is: "running", "unfinished", "done", or nothing if it has none.
    pub init: String,
    pub script: String,
    pub user: String,
    pub folder: PathBuf,
    /// Of all its CPUs together, in percent.
    pub load: u32,
    /// How much memory of Windows it has at the moment, in MB.
    pub held: u32,
    pub ports: Vec<Port>,
}

/// A port of a machine that Windows reaches at localhost.
#[derive(Clone, Debug, PartialEq)]
pub struct Port {
    pub windows: u16,
    pub machine: u16,
    /// Why Windows cannot use it, if so.
    pub problem: String,
    /// Whether the user added it. The others come and go with the programs in the machine.
    pub added: bool,
}

pub fn read_machines(json: &str) -> Option<Vec<Machine>> {
    let list: Value = serde_json::from_str(json).ok()?;
    let machine = |m: &Value| {
        let text = |name: &str| m[name].as_str().map(String::from);
        let number = |name: &str| m[name].as_u64().map(|n| n as u32);
        Some(Machine {
            name: text("name")?,
            system: text("system")?,
            power: match m["state"].as_str()? {
                "stopped" => Power::Off,
                "running" => Power::On,
                _ => Power::Full,
            },
            size: Size { cpus: number("cpus")?, memory: number("memoryMB")?, disk: number("diskGB")? },
            used: m["usedGB"].as_f64()?,
            drive: text("drive")?,
            resized: m["resized"].as_bool()?,
            init: text("init")?,
            script: text("script")?,
            user: text("user")?,
            folder: text("folder")?.into(),
            load: number("load").unwrap_or(0),
            held: number("heldMB").unwrap_or(0),
            ports: m["ports"].as_array().into_iter().flatten().map(read_port).collect::<Option<_>>()?,
        })
    };
    list.as_array()?.iter().map(machine).collect()
}

fn read_port(p: &Value) -> Option<Port> {
    let number = |name: &str| p[name].as_u64().and_then(|n| u16::try_from(n).ok());
    Some(Port {
        windows: number("windows")?,
        machine: number("machine")?,
        problem: p["problem"].as_str()?.into(),
        added: p["added"].as_bool()?,
    })
}

/// A line that vm.exe writes while it works.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Notice {
    event: String,
    pub code: String,
    pub percent: Option<u64>,
    text: String,
}

impl Notice {
    pub fn read(line: &str) -> Self {
        let json: Value = serde_json::from_str(line).unwrap_or_default();
        if !json.is_object() {
            return Self::error(line.trim());
        }
        let field = |name: &str| json[name].as_str().unwrap_or_default().to_string();
        Self { event: field("event"), code: field("code"), percent: json["percent"].as_u64(), text: field("text") }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self { event: "error".into(), text: text.into(), ..Self::default() }
    }

    pub fn failed(&self) -> bool {
        self.event == "error"
    }

    pub fn is_warning(&self) -> bool {
        self.event == "warning"
    }

    /// What to tell the user about it, if anything.
    pub fn say(&self, machine: &str) -> Option<String> {
        let first = self.text.lines().next().unwrap_or_default();
        Some(match (self.event.as_str(), self.code.as_str()) {
            ("downloading", "qemu") => "正在下載 QEMU…".into(),
            ("downloading", "vm") => "正在下載新版…".into(),
            ("downloading", system) => format!("正在下載 {}…", system_name(system)),
            ("starting", _) => "正在開機…".into(),
            ("hangs", _) => "開機卡住了，正在重新開機…".into(),
            ("ready", _) => "已經開機，正在準備…".into(),
            ("compacting", _) => "正在把沒在用的硬碟空間還給 Windows…".into(),
            ("waiting", _) => "別的 vm 指令正在用這台，等它做完…".into(),
            ("init", _) => "正在執行初始化腳本…".into(),
            ("warning", _) => first.into(),
            ("error", "memory") => "Windows 剩下的記憶體不夠。先關掉一些程式，或把這台的記憶體調小。".into(),
            ("error", "disk full") => "C 槽滿了，它先停住。清出空間後會自己繼續。".into(),
            ("error", "user") => "Linux 自己已經有這個使用者名稱，請換一個。".into(),
            ("error", "missing") => format!("沒有 {machine} 這台虛擬機。"),
            ("error", "exists") => format!("已經有 {machine} 這台虛擬機，請換一個名稱。"),
            ("error", "busy") => "別的 vm 指令一直在用這台，等一下再試。".into(),
            ("error", "no qemu") => "還沒有 QEMU，請先到「設定」下載。".into(),
            ("error", "qemu") => format!("QEMU 沒有準備好：{first}"),
            ("error", "download") => format!("下載 Linux 失敗：{first}"),
            ("error", "init") => "初始化腳本失敗。虛擬機還在，看過記錄、改好腳本後可以重跑。".into(),
            ("error", "interrupted") => "還沒開好就被關掉了。".into(),
            ("error", "still on") => "過了 90 秒還沒關機，可以改用「強制關機」。".into(),
            ("error", "lost") => "連線斷了，它可能已經關機。".into(),
            ("error", "off") => "這台沒有開機。".into(),
            ("error", _) => first.into(),
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct About {
    pub version: String,
    pub updates: bool,
    /// The folder with QEMU, empty if there is none.
    pub qemu: String,
}

/// What the user wants with a machine, or with vm.exe itself.
#[derive(Clone, Debug, PartialEq)]
pub enum Work {
    New(New),
    Start,
    Stop,
    Cut,
    Delete,
    Resize(Size),
    /// Run this script, or the one that it had the last time if this is empty.
    Init(String),
    AddPort(u16, u16),
    RemovePort(u16),
    /// Use the QEMU in this folder or zip, or download it if this is empty.
    Qemu(String),
    Update,
    Updates(bool),
}

/// A machine that is not there yet.
#[derive(Clone, Debug, PartialEq)]
pub struct New {
    pub system: &'static str,
    pub name: String,
    pub user: String,
    pub size: Size,
    /// Sets it up. Empty for none.
    pub script: String,
}

impl Work {
    fn args(&self, machine: &str) -> Vec<String> {
        let words = |words: &[&str]| words.iter().map(|word| word.to_string()).collect::<Vec<_>>();
        match self {
            Self::New(new) => {
                let mut args = words(&["new", &new.name, "--os", new.system, "--user", &new.user]);
                args.extend(new.size.args());
                if !new.script.is_empty() {
                    args.extend(["--init".into(), new.script.clone()]);
                }
                args
            }
            Self::Start => words(&["start", machine]),
            Self::Stop => words(&["stop", machine]),
            Self::Cut => words(&["stop", machine, "--force"]),
            Self::Delete => words(&["rm", machine, "--yes"]),
            Self::Resize(size) => words(&["set", machine]).into_iter().chain(size.args()).collect(),
            Self::Init(script) if script.is_empty() => words(&["init", machine]),
            Self::Init(script) => words(&["init", machine, script]),
            Self::AddPort(windows, to) => words(&["port", machine, &format!("{windows}:{to}")]),
            Self::RemovePort(windows) => words(&["port", machine, &windows.to_string(), "--remove"]),
            Self::Qemu(path) if path.is_empty() => words(&["qemu", "download"]),
            Self::Qemu(path) => words(&["qemu", path]),
            Self::Update => words(&["update"]),
            Self::Updates(on) => words(&["update", if *on { "on" } else { "off" }]),
        }
    }

    /// What to say until vm.exe says something.
    pub fn begin(&self) -> &'static str {
        match self {
            Self::New(_) => "正在建立…",
            Self::Start => "正在開機…",
            Self::Stop => "正在關機…",
            Self::Cut => "正在強制關機…",
            Self::Delete => "正在刪除…",
            Self::Resize(_) => "正在調整規格…",
            Self::Init(_) => "正在準備執行初始化腳本…",
            Self::AddPort(..) | Self::RemovePort(_) => "正在更新連接埠…",
            Self::Qemu(_) => "正在準備 QEMU…",
            Self::Update => "正在檢查更新…",
            Self::Updates(_) => "正在儲存…",
        }
    }

    /// Whether this needs QEMU.
    pub fn runs(&self) -> bool {
        matches!(self, Self::New(_) | Self::Start | Self::Init(_))
    }
}

/// What the threads tell the window.
pub enum Message {
    Machines(Result<Vec<Machine>, String>),
    About(Option<About>),
    Working(String, Notice),
    Done(String, Result<(), Notice>),
}

#[derive(Clone)]
pub struct Host {
    pub program: PathBuf,
    pub to: Sender<Message>,
    pub egui: Context,
}

impl Host {
    fn tell(&self, message: Message) -> bool {
        let heard = self.to.send(message).is_ok();
        self.egui.request_repaint();
        heard
    }

    fn command(&self, args: &[String]) -> Command {
        let mut command = quiet(&self.program);
        command.arg("--json").args(args);
        command
    }

    /// Tells the window of every change of a machine, for as long as it is open.
    pub fn watch(&self) {
        let host = self.clone();
        thread::spawn(move || {
            loop {
                let why = host.follow().unwrap_or_else(|| "vm.exe 沒有回應".into());
                if !host.tell(Message::Machines(Err(why))) {
                    return;
                }
                thread::sleep(Duration::from_secs(3));
            }
        });
    }

    /// Returns why there are no more news.
    fn follow(&self) -> Option<String> {
        if !self.program.is_file() {
            return Some(format!("找不到 {}。它要和 vm-gui.exe 放在同一個資料夾。", self.program.display()));
        }
        let mut watch = self.command(&["watch".into()]);
        let child = watch.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(why) => return Some(format!("無法執行 {}：{why}", self.program.display())),
        };
        let errors = child.stderr.take().map(|from| thread::spawn(move || last_error(BufReader::new(from))));
        for line in BufReader::new(child.stdout.take()?).lines().map_while(Result::ok) {
            if let Some(machines) = read_machines(&line)
                && !self.tell(Message::Machines(Ok(machines)))
            {
                break;
            }
        }
        end(child);
        let error = errors?.join().ok()??;
        if error.code == "usage" {
            return Some("vm.exe 的版本和這個視窗不一樣，請換成同一個發行版裡的。".into());
        }
        error.say(ITSELF)
    }

    pub fn learn_about(&self) {
        let host = self.clone();
        thread::spawn(move || {
            let about = host.about();
            host.tell(Message::About(about));
        });
    }

    fn about(&self) -> Option<About> {
        let ask = |what: &str| -> Option<Value> {
            let out = self.command(&[what.into()]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
            serde_json::from_slice(&out.stdout).ok()
        };
        let version = ask("version")?;
        Some(About {
            version: version["version"].as_str()?.into(),
            updates: version["updates"].as_bool()?,
            qemu: ask("qemu")?["path"].as_str()?.into(),
        })
    }

    /// Does one thing after the other with a machine, until one fails.
    pub fn work(&self, machine: &str, all: Vec<Work>) {
        let (host, machine) = (self.clone(), machine.to_string());
        thread::spawn(move || {
            let done = all.iter().try_for_each(|work| {
                host.ask(&work.args(&machine), |notice| {
                    host.tell(Message::Working(machine.clone(), notice));
                })
            });
            host.tell(Message::Done(machine, done));
        });
    }

    fn ask(&self, args: &[String], hear: impl Fn(Notice)) -> Result<(), Notice> {
        let child = self.command(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn();
        let mut child = child.map_err(|why| Notice::error(format!("無法執行 {}：{why}", self.program.display())))?;
        let mut failure = None;
        for line in child.stderr.take().into_iter().flat_map(|from| BufReader::new(from).lines()).map_while(Result::ok)
        {
            match Notice::read(&line) {
                notice if notice.failed() => failure = Some(notice),
                notice => hear(notice),
            }
        }
        match child.wait() {
            Ok(status) if status.success() => Ok(()),
            _ => Err(failure.unwrap_or_else(|| Notice::error("vm.exe 沒有做完。"))),
        }
    }
}

fn last_error(from: impl BufRead) -> Option<Notice> {
    from.lines().map_while(Result::ok).map(|line| Notice::read(&line)).filter(Notice::failed).last()
}

fn end(mut child: Child) {
    drop(child.stdin.take());
    let _ = child.wait();
}

/// A program without a console window.
fn quiet(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(
        &mut command,
        windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
    );
    command
}

/// Opens a page, a folder or a drive with the program that Windows has for it.
pub fn open(what: &str) {
    let _ = quiet(Path::new("explorer.exe")).arg(what).spawn();
}

pub fn open_as_text(file: &Path) {
    let _ = quiet(Path::new("notepad.exe")).arg(file).spawn();
}

/// Opens a console with a shell in the machine. The console stays when that fails, to show why.
pub fn open_shell(program: &Path, machine: &str) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let line = format!("/c \"title {machine} & \"{}\" shell {machine} || pause\"", program.display());
        let mut command = Command::new("cmd.exe");
        command.raw_arg(line).creation_flags(windows_sys::Win32::System::Threading::CREATE_NEW_CONSOLE);
        command.spawn()?;
    }
    #[cfg(not(windows))]
    let _ = (program, machine);
    Ok(())
}

/// VS Code, if it is installed.
pub fn editor() -> Option<PathBuf> {
    let places = [("LOCALAPPDATA", "Programs"), ("ProgramFiles", "")];
    let places = places.iter().filter_map(|(base, rest)| Some(Path::new(&std::env::var_os(base)?).join(rest)));
    places.map(|place| place.join("Microsoft VS Code/Code.exe")).find(|program| program.is_file())
}

pub fn open_in_editor(editor: &Path, machine: &Machine) {
    let (host, home) = (format!("ssh-remote+vm-{}", machine.name), format!("/home/{}", machine.user));
    let _ = quiet(editor).args(["--remote", &host, &home]).spawn();
}

pub fn all_cpus() -> u32 {
    thread::available_parallelism().map_or(1, |all| all.get() as u32)
}

/// How much is free, and how much there is, in MB.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Room {
    pub free: u32,
    pub all: u32,
}

/// What all programs on Windows share.
#[derive(Default)]
pub struct Computer {
    /// Of all CPUs together, in percent. None until it was seen twice.
    pub load: Option<u32>,
    pub memory: Room,
    /// The disk with the machines, and its letter.
    pub disk: Room,
    pub drive: String,
    /// How long the CPUs did nothing, and how long there was, when it was last seen.
    #[cfg(windows)]
    times: Option<(u64, u64)>,
}

impl Computer {
    #[cfg(not(windows))]
    pub fn look(&mut self, _: &Path) {}

    #[cfg(windows)]
    pub fn look(&mut self, folder: &Path) {
        let now = times();
        if let (Some((idle, all)), Some((idle_before, all_before))) = (now, self.times) {
            let passed = (all - all_before).max(1);
            self.load = Some((100 - (idle - idle_before).min(passed) * 100 / passed) as u32);
        }
        self.times = now;
        self.memory = memory();
        self.disk = disk(folder);
        self.drive = folder.to_string_lossy().split(':').next().unwrap_or_default().to_uppercase();
    }
}

#[cfg(windows)]
fn times() -> Option<(u64, u64)> {
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetSystemTimes};
    let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return None;
    }
    let ticks = |time: FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
    // Windows counts idle time as time of the kernel.
    Some((ticks(idle), ticks(kernel) + ticks(user)))
}

#[cfg(windows)]
fn memory() -> Room {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut memory = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..unsafe { std::mem::zeroed() } };
    if unsafe { GlobalMemoryStatusEx(&mut memory) } == 0 {
        return Room::default();
    }
    Room { free: (memory.ullAvailPhys >> 20) as u32, all: (memory.ullTotalPhys >> 20) as u32 }
}

#[cfg(windows)]
fn disk(folder: &Path) -> Room {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let folder: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let (mut free, mut all) = (0, 0);
    if unsafe { GetDiskFreeSpaceExW(folder.as_ptr(), &mut free, &mut all, std::ptr::null_mut()) } == 0 {
        return Room::default();
    }
    Room { free: (free >> 20) as u32, all: (all >> 20) as u32 }
}

/// How much memory this computer has, in MB.
pub fn all_memory() -> u32 {
    #[cfg(windows)]
    if let Room { all: all @ 1.., .. } = memory() {
        return all;
    }
    16 * 1024
}

/// The end of a text file, without what terminals would do with it.
pub fn read_log(file: &Path) -> std::io::Result<String> {
    use std::io::{Seek, SeekFrom};
    const MOST: u64 = 1 << 20;
    let mut file = std::fs::File::open(file)?;
    let length = file.metadata()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(MOST)))?;
    let mut bytes = Vec::new();
    file.take(MOST).read_to_end(&mut bytes)?;
    Ok(plain(&String::from_utf8_lossy(&bytes)))
}

/// Leaves out escape sequences, and what a line had before its last carriage return.
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut line = 0;
    let mut all = text.chars().peekable();
    while let Some(c) = all.next() {
        match c {
            '\x1b' => match all.next() {
                Some('[') => {
                    all.by_ref().find(|c| ('@'..='~').contains(c));
                }
                Some(']') => {
                    while let Some(c) = all.next() {
                        if c == '\x07' || c == '\x1b' && all.next_if_eq(&'\\').is_some() {
                            break;
                        }
                    }
                }
                Some('(' | ')') => {
                    all.next();
                }
                _ => {}
            },
            '\r' if all.peek() == Some(&'\n') || all.peek() == Some(&'\r') => {}
            '\r' => out.truncate(line),
            '\n' => {
                out.push('\n');
                line = out.len();
            }
            '\t' => out.push_str("    "),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}
