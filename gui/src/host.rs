//! vm.exe, which does the work. It is asked in threads, and the window hears of it by messages.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::docker::ToRun;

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
    /// It is on but does not let anybody in yet.
    Starting,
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
    /// Whether the user switched Docker on.
    pub docker: bool,
    /// Whether it is there, also when it is switched off.
    pub docker_installed: bool,
    /// Whether names like web.localhost lead to its containers.
    pub names: bool,
    /// Whether the server of a Kubernetes is in it.
    pub kubernetes: bool,
    pub kubernetes_installed: bool,
    /// How many containers are its nodes, or 0 if the machine itself is one.
    pub kubernetes_nodes: u32,
    /// The cluster that it belongs to, or nothing.
    pub cluster: String,
    /// Whether it is deleted together with the cluster.
    pub made: bool,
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
                "running" if m["ready"].as_bool()? => Power::On,
                "running" => Power::Starting,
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
            docker: m["docker"].as_bool()?,
            docker_installed: m["dockerInstalled"].as_bool()?,
            names: m["names"] == true,
            kubernetes: m["kubernetes"].as_bool()?,
            kubernetes_installed: m["kubernetesInstalled"].as_bool()?,
            kubernetes_nodes: number("kubernetesNodes")?,
            cluster: text("cluster")?,
            made: m["madeForCluster"].as_bool()?,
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

/// What Docker in a machine has.
#[derive(Clone, Debug, PartialEq)]
pub struct Docker {
    /// Whether it answers.
    pub on: bool,
    pub containers: Vec<Container>,
    pub images: Vec<Image>,
    /// Without those of the nodes of Kubernetes.
    pub volumes: Vec<Volume>,
    pub networks: Vec<Network>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Container {
    pub id: String,
    pub name: String,
    /// Of Compose, and what the container is there. Empty without Compose.
    pub project: String,
    pub service: String,
    pub image: String,
    pub image_id: String,
    /// Seconds since 1970.
    pub created: u64,
    /// As Docker calls it.
    pub state: String,
    pub exit: u32,
    /// Of all CPUs of the machine together, in percent.
    pub load: u32,
    /// In MB.
    pub held: u32,
    /// Of the machine, that lead to the container.
    pub ports: Vec<u16>,
    pub volumes: Vec<String>,
    pub networks: Vec<String>,
    /// Like web.localhost, or nothing if it seems to have no web page.
    pub address: String,
    /// The namespace, the pod and the name there, with "/" between them, if Kubernetes made it.
    pub pod: String,
    /// Whether it is a node of Kubernetes.
    pub node: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub id: String,
    pub names: Vec<String>,
    /// In MB.
    pub size: u32,
    pub created: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Volume {
    pub name: String,
    pub project: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Network {
    pub name: String,
    pub driver: String,
    pub subnet: String,
    pub project: String,
}

impl Container {
    pub fn runs(&self) -> bool {
        matches!(self.state.as_str(), "running" | "paused" | "restarting")
    }

    /// Whether it is the user who starts and stops it, and not Kubernetes.
    pub fn is_own(&self) -> bool {
        self.pod.is_empty() && !self.node
    }

    pub fn known_as(&self) -> &str {
        if self.pod.is_empty() { &self.name } else { &self.pod }
    }
}

pub fn read_docker(json: &[u8]) -> Option<Docker> {
    let json: Value = serde_json::from_slice(json).ok()?;
    let text = |of: &Value, name: &str| of[name].as_str().map(String::from);
    let number = |of: &Value, name: &str| of[name].as_u64();
    let words = |of: &Value, name: &str| -> Option<Vec<String>> {
        of[name].as_array()?.iter().map(|word| word.as_str().map(String::from)).collect()
    };
    let container = |c: &Value| {
        let ports = c["ports"].as_array()?.iter().map(|port| u16::try_from(port.as_u64()?).ok());
        Some(Container {
            id: text(c, "id")?,
            name: text(c, "name")?,
            project: text(c, "project")?,
            service: text(c, "service")?,
            image: text(c, "image")?,
            image_id: text(c, "imageID")?,
            created: number(c, "created")?,
            state: text(c, "state")?,
            exit: number(c, "exitCode")? as u32,
            load: number(c, "load")? as u32,
            held: number(c, "heldMB")? as u32,
            ports: ports.collect::<Option<_>>()?,
            volumes: words(c, "volumes")?,
            networks: words(c, "networks")?,
            address: text(c, "address")?,
            pod: text(c, "pod")?,
            node: c["node"].as_bool()?,
        })
    };
    let image = |i: &Value| {
        let created = i["created"].as_i64()?.max(0) as u64;
        Some(Image { id: text(i, "id")?, names: words(i, "names")?, size: number(i, "mb")? as u32, created })
    };
    let volume = |v: &Value| Some(Volume { name: text(v, "name")?, project: text(v, "project")? });
    let network = |n: &Value| {
        let (name, driver) = (text(n, "name")?, text(n, "driver")?);
        Some(Network { name, driver, subnet: text(n, "subnet")?, project: text(n, "project")? })
    };
    let mut docker = Docker {
        on: json["on"].as_bool()?,
        containers: json["containers"].as_array()?.iter().map(container).collect::<Option<_>>()?,
        images: json["images"].as_array()?.iter().map(image).collect::<Option<_>>()?,
        volumes: json["volumes"].as_array()?.iter().map(volume).collect::<Option<_>>()?,
        networks: json["networks"].as_array()?.iter().map(network).collect::<Option<_>>()?,
    };
    // Each node has four without a name.
    let of_nodes: Vec<_> =
        docker.containers.iter().filter(|its| its.node).flat_map(|its| its.volumes.clone()).collect();
    docker.volumes.retain(|its| !of_nodes.contains(&its.name));
    Some(docker)
}

/// A kind of thing that Kubernetes has a list of, also one that the user added.
#[derive(Clone, Debug, PartialEq)]
pub struct Type {
    /// As kubectl takes it, for example deployments.apps.
    pub name: String,
    /// As it is called in a YAML file.
    pub kind: String,
    pub group: String,
    /// Whether each of them is in a namespace.
    pub spaced: bool,
    pub count: u32,
}

/// All of one type, with what kubectl tells about each.
#[derive(Clone, Debug, PartialEq)]
pub struct Objects {
    pub columns: Vec<String>,
    pub all: Vec<Object>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Object {
    pub space: String,
    pub name: String,
    /// Seconds since 1970, or 0 if it does not tell.
    pub created: u64,
    /// As many as there are columns.
    pub cells: Vec<String>,
}

pub fn read_types(json: &[u8]) -> Option<Vec<Type>> {
    let json: Value = serde_json::from_slice(json).ok()?;
    let read = |its: &Value| {
        let text = |name: &str| its[name].as_str().map(String::from);
        let (name, kind, group) = (text("name")?, text("kind")?, text("group")?);
        Some(Type { name, kind, group, spaced: its["namespaced"].as_bool()?, count: its["count"].as_u64()? as u32 })
    };
    json.as_array()?.iter().map(read).collect()
}

pub fn read_objects(json: &[u8]) -> Option<Objects> {
    let json: Value = serde_json::from_slice(json).ok()?;
    let words = |of: &Value| -> Option<Vec<String>> {
        of.as_array()?.iter().map(|word| word.as_str().map(String::from)).collect()
    };
    let read = |its: &Value| {
        let text = |name: &str| its[name].as_str().map(String::from);
        let created = its["created"].as_i64()?.max(0) as u64;
        Some(Object { space: text("namespace")?, name: text("name")?, created, cells: words(&its["cells"])? })
    };
    let all = json["objects"].as_array()?.iter().map(read).collect::<Option<_>>()?;
    Some(Objects { columns: words(&json["columns"])?, all })
}

/// What Kubernetes has.
#[derive(Clone, Debug, PartialEq)]
pub struct Kube {
    /// Whether it answers.
    pub on: bool,
    pub nodes: Vec<Node>,
    pub workloads: Vec<Workload>,
    pub pods: Vec<Pod>,
    pub services: Vec<Service>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    /// Of the machine that it is.
    pub name: String,
    pub ready: bool,
    pub server: bool,
    pub version: String,
    pub address: String,
    pub cpus: u32,
    /// In MB.
    pub memory: u32,
}

/// What keeps pods running.
#[derive(Clone, Debug, PartialEq)]
pub struct Workload {
    /// "deployment", "statefulset" or "daemonset".
    pub kind: String,
    pub space: String,
    pub name: String,
    pub ready: u32,
    pub wanted: u32,
    pub images: Vec<String>,
    /// Seconds since 1970.
    pub created: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pod {
    pub space: String,
    pub name: String,
    /// As kubectl calls it.
    pub state: String,
    /// How many of its containers are.
    pub ready: u32,
    pub containers: Vec<String>,
    pub restarts: u32,
    pub node: String,
    pub created: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Service {
    pub space: String,
    pub name: String,
    pub kind: String,
    pub ports: Vec<u16>,
    /// Like web.default.k8s.localhost, or nothing if it seems to have no web page.
    pub address: String,
}

pub fn read_kube(json: &[u8]) -> Option<Kube> {
    let json: Value = serde_json::from_slice(json).ok()?;
    let text = |of: &Value, name: &str| of[name].as_str().map(String::from);
    let number = |of: &Value, name: &str| of[name].as_i64().map(|number| number.max(0) as u64);
    let words = |of: &Value, name: &str| -> Option<Vec<String>> {
        of[name].as_array()?.iter().map(|word| word.as_str().map(String::from)).collect()
    };
    let node = |n: &Value| {
        Some(Node {
            name: text(n, "name")?,
            ready: n["ready"].as_bool()?,
            server: n["server"].as_bool()?,
            version: text(n, "version")?,
            address: text(n, "address")?,
            cpus: number(n, "cpus")? as u32,
            memory: number(n, "memoryMB")? as u32,
        })
    };
    let workload = |w: &Value| {
        Some(Workload {
            kind: text(w, "kind")?,
            space: text(w, "namespace")?,
            name: text(w, "name")?,
            ready: number(w, "ready")? as u32,
            wanted: number(w, "wanted")? as u32,
            images: words(w, "images")?,
            created: number(w, "created")?,
        })
    };
    let pod = |p: &Value| {
        Some(Pod {
            space: text(p, "namespace")?,
            name: text(p, "name")?,
            state: text(p, "state")?,
            ready: number(p, "ready")? as u32,
            containers: words(p, "containers")?,
            restarts: number(p, "restarts")? as u32,
            node: text(p, "node")?,
            created: number(p, "created")?,
        })
    };
    let service = |s: &Value| {
        let ports = s["ports"].as_array()?.iter().map(|port| u16::try_from(port.as_u64()?).ok());
        Some(Service {
            space: text(s, "namespace")?,
            name: text(s, "name")?,
            kind: text(s, "type")?,
            ports: ports.collect::<Option<_>>()?,
            address: text(s, "address")?,
        })
    };
    Some(Kube {
        on: json["on"].as_bool()?,
        nodes: json["nodes"].as_array()?.iter().map(node).collect::<Option<_>>()?,
        workloads: json["workloads"].as_array()?.iter().map(workload).collect::<Option<_>>()?,
        pods: json["pods"].as_array()?.iter().map(pod).collect::<Option<_>>()?,
        services: json["services"].as_array()?.iter().map(service).collect::<Option<_>>()?,
    })
}

/// What is at a path in a container.
#[derive(Clone, Debug, PartialEq)]
pub enum Inside {
    Folder(Vec<Entry>),
    /// Without lines it is something else than text.
    File {
        bytes: u64,
        lines: Option<Vec<String>>,
        cut: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    /// "folder", "file" or "other".
    pub kind: String,
    /// Where a link leads.
    pub to: String,
    pub bytes: u64,
    /// Seconds since 1970.
    pub changed: u64,
}

pub fn read_inside(json: &[u8]) -> Option<Inside> {
    let json: Value = serde_json::from_slice(json).ok()?;
    if !json["folder"].as_bool()? {
        let (bytes, text) = (json["bytes"].as_u64()?, json["text"].as_str());
        let cut = text.is_some_and(|text| (text.len() as u64) < bytes);
        let lines = text.map(|text| plain(text).lines().map(String::from).collect());
        return Some(Inside::File { bytes, lines, cut });
    }
    let entry = |e: &Value| {
        let text = |name: &str| e[name].as_str().map(String::from);
        Some(Entry {
            name: text("name")?,
            kind: text("kind")?,
            to: text("to")?,
            bytes: e["bytes"].as_u64()?,
            changed: e["changed"].as_i64()?.max(0) as u64,
        })
    };
    json["entries"].as_array()?.iter().map(entry).collect::<Option<_>>().map(Inside::Folder)
}

/// What Docker remembers of making an image.
#[derive(Clone, Debug, PartialEq)]
pub struct Build {
    pub id: String,
    pub name: String,
    /// As buildx calls it: Running, Completed, Error or Canceled.
    pub state: String,
    pub begin: String,
    pub end: String,
    pub steps: u64,
    /// How many of the steps were done before.
    pub cached: u64,
}

pub fn read_builds(lines: &[u8]) -> Vec<Build> {
    let build = |line: &[u8]| {
        let its: Value = serde_json::from_slice(line).ok()?;
        let text = |name: &str| its[name].as_str().unwrap_or_default().to_string();
        Some(Build {
            id: text("ref").rsplit('/').next().filter(|id| !id.is_empty())?.into(),
            name: text("name"),
            state: text("status"),
            begin: text("created_at"),
            end: text("completed_at"),
            steps: its["total_steps"].as_u64().unwrap_or(0),
            cached: its["cached_steps"].as_u64().unwrap_or(0),
        })
    };
    lines.split(|byte| *byte == b'\n').filter_map(build).collect()
}

/// The last lines of something that can go on for ever.
#[derive(Default)]
pub struct Tail {
    pub lines: VecDeque<String>,
    bytes: usize,
}

impl Tail {
    pub const LINES: usize = 5000;
    const BYTES: usize = 4 << 20;

    pub fn add(&mut self, line: &[u8]) {
        let line = plain(&String::from_utf8_lossy(line)).trim_end_matches('\n').to_string();
        self.bytes += line.len();
        self.lines.push_back(line);
        while self.lines.len() > Self::LINES || self.bytes > Self::BYTES {
            self.bytes -= self.lines.pop_front().map_or(0, |line| line.len());
        }
    }
}

/// Nothing until the first time.
pub type Latest<T> = Feed<Option<Arc<T>>>;

/// What a vm.exe says that goes on until this is dropped.
pub struct Feed<T> {
    pub seen: Arc<Mutex<T>>,
    pub since: Instant,
    /// When it said something last.
    pub told: Arc<Mutex<Instant>>,
    /// With why, if vm.exe could not do it.
    ended: Arc<OnceLock<Option<Notice>>>,
    /// It ends with this.
    _input: Option<ChildStdin>,
}

impl<T> Feed<T> {
    pub fn ended(&self) -> bool {
        self.ended.get().is_some()
    }

    pub fn failure(&self) -> Option<&Notice> {
        self.ended.get()?.as_ref()
    }

    pub fn quiet(&self) -> Duration {
        self.told.lock().expect("no thread panics").elapsed()
    }
}

/// A line that vm.exe writes while it works.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Notice {
    event: String,
    pub code: String,
    pub percent: Option<u64>,
    pub text: String,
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

    fn begin(text: String) -> Self {
        Self { event: "begin".into(), text, ..Self::default() }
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
        let first = first.strip_prefix("Error response from daemon: ").unwrap_or(first);
        Some(match (self.event.as_str(), self.code.as_str()) {
            ("downloading", "qemu") => "正在下載 QEMU…".into(),
            ("downloading", "vm") => "正在下載新版…".into(),
            ("downloading", "docker") => "正在下載 Docker…".into(),
            ("downloading", "kubernetes") => "正在下載 Kubernetes…".into(),
            ("downloading", system) => format!("正在下載 {}…", system_name(system)),
            ("starting", _) => "正在開機…".into(),
            ("hangs", _) => "開機卡住了，正在重新開機…".into(),
            ("ready", _) => "已經開機，正在準備…".into(),
            ("compacting", _) => "正在把沒在用的硬碟空間還給 Windows…".into(),
            ("waiting", _) => "別的 vm 指令正在用這台，等它做完…".into(),
            ("init", _) => "正在執行初始化腳本…".into(),
            ("docker", "start") => "正在啟動 Docker…".into(),
            ("docker", _) => "正在安裝 Docker…".into(),
            ("kubernetes", "start") => "正在啟動 Kubernetes…".into(),
            ("kubernetes", _) => "正在安裝 Kubernetes…".into(),
            ("creating", _) => format!("正在建立 {}…", first.strip_prefix("creating ").unwrap_or(first)),
            ("pulling", image) => format!("正在下載 {image}…"),
            ("warning" | "begin", _) => first.into(),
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
            ("error", "docker") => "Docker 沒有設定好。看過記錄後可以再試一次。".into(),
            ("error", "kubernetes") => "Kubernetes 沒有設定好。看過記錄後可以再試一次。".into(),
            ("error", "cluster") => "叢集的主要節點在這台。要刪除整個叢集，請到「Kubernetes」。".into(),
            ("error", "interrupted") => "還沒開好就被關掉了。".into(),
            ("error", "still on") => "等了很久還沒關機，可以改用「強制關機」。".into(),
            ("error", "lost") => "連線斷了，它可能已經關機。".into(),
            ("error", "off") => "這台沒有開機。".into(),
            ("error", _) => explain(first).unwrap_or_else(|| first.into()),
            _ => return None,
        })
    }
}

/// The failures of Docker that a user can do something about.
fn explain(failure: &str) -> Option<String> {
    if failure.contains("port is already allocated") || failure.contains("address already in use") {
        let port: String = failure.split_once("0.0.0.0:")?.1.chars().take_while(char::is_ascii_digit).collect();
        return Some(format!("虛擬機裡已經有程式在用 {port}，請換一個連接埠。"));
    }
    if failure == "configured logging driver does not support reading" {
        return Some("這個容器的記錄不是由 Docker 保存，在這裡看不到。".into());
    }
    let image = failure.strip_prefix("pull access denied for ")?.split(',').next()?;
    Some(format!("沒有 {image} 這個映像檔，或是要先在終端機執行 docker login。"))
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
    /// Switch Docker on or off.
    Docker(bool),
    Kubernetes(bool),
    /// Switch Kubernetes on with so many containers as its nodes.
    Nodes(u32),
    /// Delete Kubernetes and all that is in it.
    NoKubernetes,
    /// Give its nodes images of Docker, after what to call them.
    Load(String, Vec<String>),
    Cluster(Cluster),
    /// What to do with the cluster of this name: start, stop or rm.
    OfCluster(String, &'static str),
    Pull(String),
    /// A new container.
    Run(ToRun),
    Order(Order),
}

/// A command in the machine.
#[derive(Clone, Debug, PartialEq)]
pub struct Order {
    /// What it is about, for when it fails.
    pub what: String,
    /// What to say until it is done.
    pub begin: String,
    /// One is for the shell of the machine as it is, several are words.
    pub args: Vec<String>,
    pub file: Option<Through>,
}

/// A file on Windows that a command in the machine reads or writes.
#[derive(Clone, Debug, PartialEq)]
pub enum Through {
    From(PathBuf),
    /// It is only there once all of it is.
    To(PathBuf),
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

/// A cluster that is not there yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Cluster {
    pub name: String,
    pub nodes: u32,
    /// Those that are there already.
    pub machines: Vec<String>,
    /// Of the machines that are made for it.
    pub system: &'static str,
    pub size: Size,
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
            Self::Docker(on) => words(&["docker", machine, if *on { "on" } else { "off" }]),
            Self::Kubernetes(on) => words(&["kubernetes", machine, if *on { "on" } else { "off" }]),
            Self::Nodes(nodes) => words(&["kubernetes", machine, "on", "--nodes", &nodes.to_string()]),
            Self::NoKubernetes => words(&["kubernetes", machine, "rm", "--yes"]),
            Self::Load(_, images) => {
                words(&["kubernetes", machine, "load"]).into_iter().chain(images.clone()).collect()
            }
            Self::Cluster(its) => {
                let mut args = words(&["cluster", &its.name, "new", "--nodes", &its.nodes.to_string()]);
                args.extend(["--os".into(), its.system.into()]);
                args.extend(its.size.args());
                args.extend(its.machines.clone());
                args
            }
            Self::OfCluster(name, "rm") => words(&["cluster", name, "rm", "--yes"]),
            Self::OfCluster(name, what) => words(&["cluster", name, what]),
            Self::Pull(image) => words(&["docker", machine, "pull", image]),
            Self::Run(container) => words(&["run", machine, "sh", "-c", &container.command()]),
            Self::Order(order) => words(&["run", machine]).into_iter().chain(order.args.clone()).collect(),
        }
    }

    /// What to say until vm.exe says something.
    pub fn begin(&self) -> String {
        let text = match self {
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
            Self::Docker(true) => "正在啟用 Docker…",
            Self::Docker(false) => "正在停用 Docker…",
            Self::Kubernetes(true) => "正在啟用 Kubernetes…",
            Self::Kubernetes(false) => "正在停用 Kubernetes…",
            Self::NoKubernetes => "正在刪除…",
            Self::Nodes(_) | Self::Cluster(_) => "正在建立叢集…",
            Self::OfCluster(_, "start") => "正在開機…",
            Self::OfCluster(_, "stop") => "正在關機…",
            Self::OfCluster(..) => "正在刪除…",
            Self::Load(what, _) => return format!("正在把 {what} 送到 Kubernetes…"),
            Self::Pull(image) => return format!("正在下載 {image}…"),
            Self::Run(container) => return format!("正在啟動 {}…", container.known_as()),
            Self::Order(order) => return order.begin.clone(),
        };
        text.into()
    }

    /// The thing in the machine that this is about, if there is one.
    pub fn about(&self) -> Option<&str> {
        match self {
            Self::Run(container) => Some(container.known_as()),
            Self::Load(what, _) => Some(what),
            Self::Order(order) => Some(&order.what),
            _ => None,
        }
    }

    /// Whether this needs QEMU.
    pub fn runs(&self) -> bool {
        matches!(
            self,
            Self::New(_)
                | Self::Start
                | Self::Init(_)
                | Self::Docker(_)
                | Self::Kubernetes(_)
                | Self::Nodes(_)
                | Self::NoKubernetes
                | Self::Cluster(_)
                | Self::OfCluster(..)
        )
    }

    /// Whether vm.exe finishes it without this window, and it takes long enough to say so.
    pub fn goes_on_alone(&self) -> bool {
        let on = matches!(self, Self::Docker(true) | Self::Kubernetes(true) | Self::Nodes(_));
        on || matches!(self, Self::New(_) | Self::Cluster(_))
    }
}

/// What the threads tell the window.
pub enum Message {
    Machines(Result<Vec<Machine>, String>),
    /// With the time of the question: a slow answer to an earlier one may come later.
    About(Instant, Option<About>),
    Working(String, Notice),
    Done(String, Result<(), Notice>),
}

/// Has the program look at what is new, also when it has no window.
pub struct Wake {
    at: Mutex<Option<Instant>>,
    tell: Box<dyn Fn() + Send + Sync>,
}

impl Wake {
    /// `tell` is called when the program has to look sooner than it knows.
    pub fn new(tell: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self { at: Mutex::new(None), tell: Box::new(tell) })
    }

    pub fn after(&self, delay: Duration) {
        let at = Instant::now() + delay.min(Duration::from_secs(3600));
        let mut next = self.at.lock().expect("no thread panics");
        if next.is_none_or(|next| at < next) {
            *next = Some(at);
            (self.tell)();
        }
    }

    /// Whether it is time to look. That is only said once.
    pub fn is_due(&self) -> bool {
        self.at.lock().expect("no thread panics").take_if(|at| *at <= Instant::now()).is_some()
    }

    pub fn next(&self) -> Option<Instant> {
        *self.at.lock().expect("no thread panics")
    }
}

/// Where this program keeps what the user decided about it: next to the settings.json of vm.exe. `base` is XDG_CONFIG_HOME.
pub fn settings_file(base: Option<OsString>, home: PathBuf) -> PathBuf {
    let base = base.map(PathBuf::from).filter(|base| base.is_absolute());
    base.unwrap_or_else(|| home.join(".config")).join("vm").join("window.json")
}

#[derive(Clone)]
pub struct Host {
    pub program: PathBuf,
    pub settings: PathBuf,
    pub to: Sender<Message>,
    pub wake: Arc<Wake>,
}

impl Host {
    fn tell(&self, message: Message) -> bool {
        let heard = self.to.send(message).is_ok();
        self.wake.after(Duration::ZERO);
        heard
    }

    /// Whether the program stays in the taskbar when its window is closed.
    pub fn stays(&self) -> bool {
        let settings = fs::read(&self.settings).ok().and_then(|json| serde_json::from_slice::<Value>(&json).ok());
        settings.is_some_and(|settings| settings["tray"] == true)
    }

    pub fn keep_stays(&self, stays: bool) -> std::io::Result<()> {
        if let Some(folder) = self.settings.parent() {
            fs::create_dir_all(folder)?;
        }
        fs::write(part(&self.settings), json!({ "tray": stays }).to_string())?;
        fs::rename(part(&self.settings), &self.settings)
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
        let child = spawn(watch.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()));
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
        let (host, asked) = (self.clone(), Instant::now());
        thread::spawn(move || {
            let about = host.about();
            host.tell(Message::About(asked, about));
        });
    }

    fn about(&self) -> Option<About> {
        let ask = |what: &str| -> Option<Value> {
            let mut command = self.command(&[what.into()]);
            let child = spawn(command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()));
            serde_json::from_slice(&child.ok()?.wait_with_output().ok()?.stdout).ok()
        };
        let version = ask("version")?;
        Some(About {
            version: version["version"].as_str()?.into(),
            updates: version["updates"].as_bool()?,
            qemu: ask("qemu")?["path"].as_str()?.into(),
        })
    }

    /// Does one thing after the other with a machine, until one fails. `job` is its name, or that, "/" and what it is about.
    pub fn work(&self, job: &str, all: Vec<Work>) {
        let (host, job) = (self.clone(), job.to_string());
        thread::spawn(move || {
            let machine = job.split('/').next().unwrap_or_default();
            let done = all.iter().enumerate().try_for_each(|(number, work)| {
                if number > 0 {
                    host.tell(Message::Working(job.clone(), Notice::begin(work.begin())));
                }
                let file = if let Work::Order(order) = work { order.file.as_ref() } else { None };
                host.ask(&work.args(machine), file, |notice| {
                    host.tell(Message::Working(job.clone(), notice));
                })
            });
            host.tell(Message::Done(job, done));
        });
    }

    pub fn watch_docker(&self, machine: &str) -> Latest<Docker> {
        self.feed(&["docker", machine, "watch"], u64::MAX, |seen, line| *seen = read_docker(line).map(Arc::new))
    }

    pub fn watch_kube(&self, machine: &str) -> Latest<Kube> {
        self.feed(&["kubernetes", machine, "watch"], u64::MAX, |seen, line| *seen = read_kube(line).map(Arc::new))
    }

    pub fn watch_types(&self, machine: &str) -> Latest<Vec<Type>> {
        self.feed(&["kubernetes", machine, "kinds"], u64::MAX, |seen, line| *seen = read_types(line).map(Arc::new))
    }

    pub fn watch_objects(&self, machine: &str, of: &str) -> Latest<Objects> {
        let take = |seen: &mut Option<Arc<Objects>>, line: &[u8]| *seen = read_objects(line).map(Arc::new);
        self.feed(&["kubernetes", machine, "list", of], u64::MAX, take)
    }

    pub fn follow_pod(&self, machine: &str, pod: &Pod) -> Feed<Tail> {
        let args = ["kubernetes", machine, "logs", &pod.space, &pod.name].into_iter();
        let args = args.chain(pod.containers.iter().map(String::as_str));
        self.feed(&args.collect::<Vec<_>>(), 64 << 10, Tail::add)
    }

    pub fn follow_logs(&self, machine: &str, containers: &[String]) -> Feed<Tail> {
        let args = ["docker", machine, "logs"].into_iter().chain(containers.iter().map(String::as_str));
        self.feed(&args.collect::<Vec<_>>(), 64 << 10, Tail::add)
    }

    /// What a command in the machine prints.
    pub fn answer(&self, machine: &str, command: &[&str]) -> Feed<Vec<u8>> {
        self.feed(&[&["run", machine], command].concat(), u64::MAX, |all: &mut Vec<u8>, line| all.extend(line))
    }

    pub fn look_inside(&self, machine: &str, container: &str, path: &str) -> Feed<Vec<u8>> {
        self.feed(&["docker", machine, "files", container, path], u64::MAX, |all: &mut Vec<u8>, line| all.extend(line))
    }

    /// buildx writes the log where others write errors.
    pub fn log_of_build(&self, machine: &str, id: &str) -> Feed<Tail> {
        let command = format!("docker buildx history logs --progress plain {} 2>&1", quote(id));
        self.feed(&["run", machine, &command], 64 << 10, Tail::add)
    }

    /// A line that is longer than `longest` comes in pieces.
    fn feed<T: Default + Send + 'static>(
        &self,
        args: &[&str],
        longest: u64,
        take: impl Fn(&mut T, &[u8]) + Send + 'static,
    ) -> Feed<T> {
        let args: Vec<_> = args.iter().map(|arg| arg.to_string()).collect();
        let mut command = self.command(&args);
        let child = spawn(command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()));
        let (seen, ended) = (Arc::new(Mutex::new(T::default())), Arc::new(OnceLock::new()));
        let (since, told) = (Instant::now(), Arc::new(Mutex::new(Instant::now())));
        let mut feed = Feed { seen: seen.clone(), since, told: told.clone(), ended: ended.clone(), _input: None };
        let mut child = match child {
            Ok(child) => child,
            Err(why) => {
                let _ = ended.set(Some(Notice::error(why.to_string())));
                return feed;
            }
        };
        feed._input = child.stdin.take();
        let wake = self.wake.clone();
        thread::spawn(move || {
            let mut from = child.stdout.take().map(BufReader::new);
            let mut line = Vec::new();
            while let Some(from) = &mut from
                && from.take(longest).read_until(b'\n', &mut line).is_ok_and(|length| length > 0)
            {
                take(&mut seen.lock().expect("no thread panics"), &line);
                *told.lock().expect("no thread panics") = Instant::now();
                line.clear();
                wake.after(Duration::from_millis(100));
            }
            let mut said = String::new();
            let _ = child.stderr.take().map(|mut from| from.read_to_string(&mut said));
            let _ = child.wait();
            let _ = ended.set(said.lines().filter(|line| !is_aside(line)).map(Notice::read).find(Notice::failed));
            wake.after(Duration::ZERO);
        });
        feed
    }

    fn ask(&self, args: &[String], file: Option<&Through>, hear: impl Fn(Notice)) -> Result<(), Notice> {
        let wrong = |path: &Path, why: std::io::Error| Notice::error(format!("{}：{why}", path.display()));
        let (mut from, mut to) = (Stdio::null(), Stdio::null());
        match file {
            None => {}
            Some(Through::From(path)) => from = File::open(path).map_err(|why| wrong(path, why))?.into(),
            Some(Through::To(path)) => to = File::create(part(path)).map_err(|why| wrong(path, why))?.into(),
        }
        let done = self.ask_with(args, from, to, hear);
        if let Some(Through::To(path)) = file {
            let kept = done.is_ok().then(|| fs::rename(part(path), path).map_err(|why| wrong(path, why)));
            if !matches!(kept, Some(Ok(()))) {
                let _ = fs::remove_file(part(path));
            }
            return done.and(kept.unwrap_or(Ok(())));
        }
        done
    }

    fn ask_with(&self, args: &[String], from: Stdio, to: Stdio, hear: impl Fn(Notice)) -> Result<(), Notice> {
        let mut command = self.command(args);
        let child = spawn(command.stdin(from).stdout(to).stderr(Stdio::piped()));
        let mut child = child.map_err(|why| Notice::error(format!("無法執行 {}：{why}", self.program.display())))?;
        let mut failure = None;
        let lines = child.stderr.take().into_iter().flat_map(|from| BufReader::new(from).lines());
        for line in lines.map_while(Result::ok).filter(|line| !is_aside(line)) {
            match Notice::read(&line) {
                notice if notice.failed() => {
                    // Other programs than vm.exe explain what failed in their first line, not in the last.
                    let ours = line.starts_with('{');
                    if ours || failure.is_none() && !notice.text.is_empty() {
                        failure = Some(notice);
                    }
                }
                notice => hear(notice),
            }
        }
        match child.wait() {
            Ok(status) if status.success() => Ok(()),
            _ => Err(failure.unwrap_or_else(|| Notice::error("vm.exe 沒有做完。"))),
        }
    }
}

/// Whether docker or kubectl only says it besides, before what went wrong: a warning, or a line of a log like
/// "E0101 08:15:36.141576    2953 memcache.go:265] ...".
fn is_aside(line: &str) -> bool {
    let warns = ["Warning:", "WARNING:"].iter().any(|word| line.starts_with(word));
    let logs = matches!(line.as_bytes(), [b'I' | b'W' | b'E', day @ .., ] if day.len() > 4 && day[..4].iter().all(u8::is_ascii_digit) && day[4] == b' ');
    warns || logs
}

fn part(path: &Path) -> PathBuf {
    path.with_added_extension("part")
}

fn last_error(from: impl BufRead) -> Option<Notice> {
    from.lines().map_while(Result::ok).map(|line| Notice::read(&line)).filter(Notice::failed).last()
}

fn end(mut child: Child) {
    drop(child.stdin.take());
    let _ = child.wait();
}

/// On a Mac, where only the tests run, a program would get the pipes of another one that starts at the same moment.
fn spawn(command: &mut Command) -> std::io::Result<Child> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = cfg!(target_os = "macos").then(|| ONE.lock());
    command.spawn()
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

/// Starts this program once more, and lets its window come to the front.
pub fn open_again(word: &str) -> std::io::Result<()> {
    let _next = Command::new(std::env::current_exe()?).arg(word).spawn()?;
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(_next.id())
    };
    Ok(())
}

pub fn open_as_text(file: &Path) {
    let _ = quiet(Path::new("notepad.exe")).arg(file).spawn();
}

/// Opens a console with a shell in the machine, or in what it has of that name, where `command` runs others.
/// The console stays when that fails, to show why.
pub fn open_shell(program: &Path, machine: &str, inside: Option<(&str, &str)>) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let (title, command) = match inside {
            Some((name, command)) => {
                (name, format!(" {command} sh -c \"command -v bash >/dev/null && exec bash; exec sh\""))
            }
            None => (machine, String::new()),
        };
        let line = format!("/c \"title {title} & \"{}\" shell {machine}{command} || pause\"", program.display());
        let mut command = Command::new("cmd.exe");
        command.raw_arg(line).creation_flags(windows_sys::Win32::System::Threading::CREATE_NEW_CONSOLE);
        command.spawn()?;
    }
    #[cfg(not(windows))]
    let _ = (program, machine, inside);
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
    let mut file = File::open(file)?;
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

/// Words for a shell in the machine that takes them as they are.
pub fn quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}
