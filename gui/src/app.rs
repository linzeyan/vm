//! What the window knows, and what happens when the user wants something.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use egui::{Align, Color32, Layout, Panel, RichText, Theme, Ui, vec2};

use crate::docker::{BUILDS, KUBERNETES, NEW, Show, Sort, ToRun};
use crate::host::{
    self, About, Cluster, Computer, Container, Docker, Feed, Host, ITSELF, Inside, Kube, Latest, Machine, Message, New,
    Notice, Objects, Order, Pod, Power, SYSTEMS, Size, Tail, Through, Type, Work, system_name,
};
use crate::kube::{self, Part, Place, Together};
use crate::look::{self, GAP, Kind, button, button_with, choice, dim, entry, icon, icon_button, look};
use crate::pages::{Log, gigabytes};

#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    /// There is no machine to show.
    Empty,
    Machine(String, Tab),
    Docker(Shelf),
    /// By its id.
    Container(String),
    /// The logs of a project of Compose.
    Project(String),
    /// What was written when an image was made, by its id and its name.
    Build(String, String),
    /// A container that is not there yet.
    Run,
    Kube(Part),
    /// By its namespace and its name.
    Pod(String, String),
    /// All things of this type in Kubernetes.
    Objects(String),
    /// One of them, by its namespace and its name.
    Object(String, String, String),
    /// A cluster that is not there yet.
    Cluster,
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

/// A kind of thing that Docker has.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shelf {
    Containers,
    Images,
    Volumes,
    Networks,
    Builds,
}

impl Shelf {
    pub const ALL: [Self; 5] = [Self::Containers, Self::Images, Self::Volumes, Self::Networks, Self::Builds];

    pub fn name(self) -> &'static str {
        match self {
            Self::Containers => "容器",
            Self::Images => "映像檔",
            Self::Volumes => "Volume",
            Self::Networks => "網路",
            Self::Builds => "建置",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Containers => icon::CONTAINER,
            Self::Images => icon::IMAGE,
            Self::Volumes => icon::VOLUME,
            Self::Networks => icon::NETWORK,
            Self::Builds => icon::BUILD,
        }
    }

    fn count(self, docker: &Docker) -> Option<usize> {
        match self {
            Self::Containers => Some(docker.containers.iter().filter(|its| its.is_own()).count()),
            Self::Images => Some(docker.images.len()),
            Self::Volumes => Some(docker.volumes.len()),
            Self::Networks => Some(docker.networks.len()),
            // Docker does not tell when there is a new one.
            Self::Builds => None,
        }
    }
}

/// What the page of a container shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum View {
    Log,
    Info,
    Files,
    Usage,
}

/// What is in a container at a path.
pub struct LookInside {
    /// The id of the container, and the path.
    place: (String, String),
    pub feed: Feed<Vec<u8>>,
    pub seen: OnceCell<Option<Rc<Inside>>>,
}

/// What is being done with a machine, or with vm.exe itself.
pub struct Job {
    pub all: Vec<Work>,
    pub text: String,
    pub percent: Option<u64>,
    pub since: Instant,
    warning: Option<String>,
}

/// What went wrong the last time.
#[derive(Default)]
pub struct Failure {
    pub text: String,
    pub again: Vec<Work>,
    pub code: String,
    /// The machine whose log says more, if the job was about several.
    pub of: Option<String>,
}

/// A file or folder that the user is asked for.
#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    ScriptForNew,
    ScriptFor(String),
    QemuFolder,
    QemuZip,
    /// An image, for this machine.
    Image(String),
    /// What the Kubernetes of this machine is to have.
    Yaml(String),
    /// Where to put what a command in this job writes, and how that is to be called.
    Save {
        machine: String,
        name: String,
        what: String,
        args: Vec<String>,
    },
    /// A file for this folder of a container.
    FileFor {
        machine: String,
        container: String,
        folder: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Question {
    Delete(String),
    Cut(String),
    /// Anything else that cannot be undone: what to do is in the job of that name.
    Sure {
        heading: String,
        text: String,
        yes: &'static str,
        job: String,
        work: Vec<Work>,
    },
}

/// What the user can choose at the icon in the taskbar.
#[derive(Clone, Debug, PartialEq)]
pub enum Choice {
    Do(String, Work),
    Open,
    Quit,
}

/// A line of the menu there. Without a choice it is only to be read, without a text it is between two groups.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub text: String,
    pub choice: Option<Choice>,
}

/// How much of the computer a machine used, for the graphs.
#[derive(Clone, Copy)]
pub struct Sample {
    pub at: Instant,
    pub load: u32,
    pub held: u32,
}

impl Sample {
    fn add_to(self, samples: &mut VecDeque<Self>) {
        samples.push_back(self);
        // One that is older stays, for the left end of the line.
        while samples.get(1).is_some_and(|second| self.at - second.at > SHOWN) {
            samples.pop_front();
        }
    }
}

pub const SHOWN: Duration = Duration::from_secs(120);

pub struct App {
    pub host: Host,
    from: Receiver<Message>,
    picked: Receiver<(Pick, PathBuf)>,
    /// Asks the user for a file or folder, and tells `picked` about it.
    pub pick: Box<dyn Fn(Pick)>,
    /// Whether the program stays in the taskbar when its window is closed.
    pub stays: bool,
    /// The machines that the menu of its icon has work for, and the one where that has just failed.
    from_menu: BTreeSet<String>,
    pub failed_from_menu: Option<String>,
    /// None until vm.exe has answered.
    pub machines: Option<Vec<Machine>>,
    /// Why there is no news from vm.exe.
    pub trouble: Option<String>,
    pub about: Option<About>,
    /// The version of vm.exe when this window was opened.
    pub first_version: Option<String>,
    /// When the question was asked that `about` is the answer to.
    learned: Option<Instant>,
    /// Whether vm.exe just found that there is no newer version.
    pub newest: bool,
    /// By the name of the machine. What is about something in it has "/" and a name for that behind it.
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
    /// The machine whose Docker is shown, if the user chose one.
    pub docker_of: Option<String>,
    pub docker: Option<(String, Latest<Docker>)>,
    seen: Option<Arc<Docker>>,
    pub used: BTreeMap<String, VecDeque<Sample>>,
    /// Of these containers.
    pub container_logs: Option<(Vec<String>, Feed<Tail>)>,
    /// What Docker knows about a container, by its id and its state.
    pub inspected: Option<(String, Feed<Vec<u8>>)>,
    pub inside: Option<LookInside>,
    /// The folder or file of the container that is shown.
    pub path: String,
    /// What buildx remembers, for as long as there are so many images.
    pub builds: Option<(usize, Feed<Vec<u8>>)>,
    /// What it wrote, by the id of the build.
    pub build_log: Option<(String, Feed<Tail>)>,
    /// How big the volumes are, for as long as there are so many.
    pub sizes: Option<(usize, Feed<Vec<u8>>)>,
    pub view: View,
    pub show: Show,
    pub sort: (Sort, bool),
    pub search: String,
    /// In the log of a container.
    pub search_log: String,
    /// The projects of Compose whose containers are not shown.
    pub closed: BTreeSet<String>,
    /// The ids of what the user chose in the table that is shown. None as long as nothing is being chosen.
    pub chosen: Option<BTreeSet<String>>,
    pub to_run: ToRun,
    pub to_pull: String,
    /// The Kubernetes that is shown, if the user chose one.
    pub kube_of: Option<Place>,
    /// What is in it, by the machine with its server.
    pub kube: Option<(String, Latest<Kube>)>,
    /// Of this pod.
    pub pod_log: Option<(String, Feed<Tail>)>,
    /// What Kubernetes knows about a pod, by its name and its state.
    pub pod_about: Option<(String, Feed<Vec<u8>>)>,
    /// The namespace that is shown, or nothing for all.
    pub kube_space: String,
    pub to_cluster: Cluster,
    /// Whether each node of it is to be a machine, and not a container.
    pub apart: bool,
    /// Where those containers are to be.
    pub together: Together,
    /// The types of things in the Kubernetes of this machine.
    pub types: Option<(String, Latest<Vec<Type>>)>,
    /// All of one type, by the machine and the type.
    pub objects: Option<((String, String), Latest<Objects>)>,
    /// What kubectl says about one, by the command for it.
    pub object: Option<(Vec<String>, Feed<Vec<u8>>)>,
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
            stays: host.stays(),
            from_menu: BTreeSet::new(),
            failed_from_menu: None,
            host,
            from,
            picked,
            pick,
            machines: None,
            trouble: None,
            about: None,
            first_version: None,
            learned: None,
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
            docker_of: None,
            docker: None,
            seen: None,
            used: BTreeMap::new(),
            container_logs: None,
            inspected: None,
            inside: None,
            path: "/".into(),
            builds: None,
            build_log: None,
            sizes: None,
            view: View::Log,
            show: Show::All,
            sort: (Sort::Name, false),
            search: String::new(),
            search_log: String::new(),
            closed: BTreeSet::from([KUBERNETES.into()]),
            chosen: None,
            to_run: ToRun::default(),
            to_pull: String::new(),
            kube_of: None,
            kube: None,
            pod_log: None,
            pod_about: None,
            kube_space: String::new(),
            to_cluster: kube::blank(),
            apart: false,
            together: Together::default(),
            types: None,
            objects: None,
            object: None,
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
                Message::About(asked, _) if self.learned.is_some_and(|last| asked < last) => {}
                Message::About(asked, about) => {
                    self.learned = Some(asked);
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
                Pick::Image(machine) => self.bring_image(&machine, path.into()),
                Pick::Yaml(machine) => self.apply(&machine, path.into()),
                Pick::Save { machine, what, args, .. } => self.save(&machine, what, args, path.into()),
                Pick::FileFor { machine, container, folder } => {
                    self.bring_file(&machine, &container, &folder, path.into());
                }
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
                if self.failures.get(&machine.name).is_some_and(|its| its.code == "still on") {
                    self.failures.remove(&machine.name);
                }
                continue;
            }
            Sample { at: now, load: machine.load, held: machine.held }.add_to(samples);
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
            _ => false,
        };
        if gone && self.machines.is_some() {
            let first = self.machines.iter().flatten().next().map(|machine| machine.name.clone());
            self.page = first.map_or(Page::Empty, |name| Page::Machine(name, Tab::Overview));
        }
    }

    /// The machine whose Docker is shown, or the one that could have it.
    pub fn docker_machine(&self) -> Option<&Machine> {
        let can = || self.machines.iter().flatten();
        let chosen = can().find(|its| self.docker_of.as_ref() == Some(&its.name));
        let on = || can().find(|its| its.docker && its.power == Power::On);
        chosen.or_else(on).or_else(|| can().find(|its| its.docker)).or_else(|| can().next())
    }

    pub fn docker(&self) -> Option<Arc<Docker>> {
        self.docker.as_ref()?.1.seen.lock().expect("no thread panics").clone()
    }

    pub fn kube(&self) -> Option<Arc<Kube>> {
        self.kube.as_ref()?.1.seen.lock().expect("no thread panics").clone()
    }

    /// Whether the machine, or its Docker or Kubernetes, is about to be off.
    fn goes_off(&self, machine: &Machine) -> bool {
        let ends = |work: &Work| match work {
            Work::Stop | Work::Cut | Work::Delete | Work::Docker(false) => true,
            Work::Kubernetes(false) | Work::NoKubernetes => true,
            Work::OfCluster(_, what) => *what != "start",
            _ => false,
        };
        let of_cluster = Place::cluster(&machine.cluster).job();
        let jobs = [&machine.name, &of_cluster].into_iter().filter_map(|job| self.jobs.get(job));
        jobs.flat_map(|job| &job.all).any(ends)
    }

    /// Keeps what vm.exe tells about Docker the same as what the page shows.
    pub fn follow_docker(&mut self) {
        let on = |its: &&Machine| its.docker && its.power == Power::On && !self.goes_off(its);
        let machine = self.docker_machine().filter(on);
        let machine = machine.map(|its| its.name.clone());
        // Another one that comes on does not take the place of what the user looks at.
        if machine.is_some() && Shelf::ALL.into_iter().any(|shelf| self.is_open(shelf)) {
            self.docker_of.clone_from(&machine);
        }
        let same = self.docker.as_ref().map(|(name, _)| name) == machine.as_ref();
        if !same || self.docker.as_ref().is_some_and(|(_, feed)| over(feed)) {
            self.docker = machine.clone().map(|name| (name.clone(), self.host.watch_docker(&name)));
        }
        let Some((machine, docker)) = machine.zip(self.docker()) else {
            self.forget_docker();
            return;
        };
        if self.seen.as_ref().is_none_or(|seen| !Arc::ptr_eq(seen, &docker)) {
            self.remember(&docker);
            self.seen = Some(docker.clone());
        }

        let shown: Vec<&Container> = match &self.page {
            Page::Container(id) => docker.containers.iter().filter(|its| its.id == *id).collect(),
            Page::Project(name) => docker.containers.iter().filter(|its| its.project == *name).collect(),
            _ => Vec::new(),
        };
        if shown.is_empty() && docker.on && matches!(self.page, Page::Container(_) | Page::Project(_)) {
            self.page = Page::Docker(Shelf::Containers);
        }
        let logs = self.view == View::Log || matches!(self.page, Page::Project(_));
        let names: Vec<String> = shown.iter().filter(|_| logs).map(|its| its.name.clone()).collect();
        let again = self.container_logs.as_ref().is_some_and(|(_, feed)| over(feed) && feed.failure().is_none());
        if again || self.container_logs.as_ref().map_or(&[][..], |(names, _)| names) != names {
            let follow = |names: Vec<String>| (names.clone(), self.host.follow_logs(&machine, &names));
            self.container_logs = (!names.is_empty()).then(|| follow(names));
        }

        let about = shown.first().filter(|_| self.view == View::Info);
        let state = about.map(|its| format!("{} {}", its.id, its.state));
        if self.inspected.as_ref().map(|(state, _)| state) != state.as_ref() {
            let feed = about.map(|its| self.host.answer(&machine, &["docker", "inspect", &its.id]));
            self.inspected = state.zip(feed);
        }
        let place = shown.first().filter(|its| self.view == View::Files && its.runs());
        let place = place.map(|its| (its.id.clone(), self.path.clone()));
        if self.inside.as_ref().map(|its| &its.place) != place.as_ref() {
            let look = |place: (String, String)| {
                let feed = self.host.look_inside(&machine, &place.0, &place.1);
                LookInside { place, feed, seen: OnceCell::new() }
            };
            self.inside = place.map(look);
        }
        let images = (self.page == Page::Docker(Shelf::Builds)).then_some(docker.images.len());
        if self.builds.as_ref().map(|(count, _)| *count) != images {
            let ask = || self.host.answer(&machine, &["docker", "buildx", "history", "ls", "--format", "json"]);
            self.builds = images.map(|count| (count, ask()));
        }
        let build = if let Page::Build(id, _) = &self.page { Some(id.clone()) } else { None };
        if self.build_log.as_ref().map(|(id, _)| id) != build.as_ref() {
            self.build_log = build.map(|id| (id.clone(), self.host.log_of_build(&machine, &id)));
        }
        let volumes = (self.page == Page::Docker(Shelf::Volumes)).then_some(docker.volumes.len());
        if self.sizes.as_ref().map(|(count, _)| *count) != volumes {
            let ask = || self.host.answer(&machine, &["docker", "system", "df", "--verbose", "--format", "json"]);
            self.sizes = volumes.map(|count| (count, ask()));
        }
    }

    /// Keeps what vm.exe tells about Kubernetes the same as what the page shows. Without its pages it is not asked.
    pub fn follow_kube(&mut self) {
        let shown = matches!(self.page, Page::Kube(_) | Page::Pod(..) | Page::Objects(_) | Page::Object(..));
        let place = self.place().filter(|_| shown);
        let on = |its: &&Machine| its.power == Power::On && !self.goes_off(its);
        let server = place.as_ref().and_then(|place| self.server(place).filter(on).map(|its| its.name.clone()));
        if server.is_some() {
            self.kube_of = place;
        }
        let same = self.kube.as_ref().map(|(name, _)| name) == server.as_ref();
        if !same || self.kube.as_ref().is_some_and(|(_, feed)| over(feed)) {
            self.kube = server.clone().map(|name| (name.clone(), self.host.watch_kube(&name)));
        }
        let Some((server, kube)) = server.zip(self.kube()).filter(|(_, kube)| kube.on) else {
            self.forget_kube();
            return;
        };
        self.follow_objects(&server);
        let pod = if let Page::Pod(space, name) = &self.page {
            let pod = kube.pods.iter().find(|its| its.space == *space && its.name == *name);
            if pod.is_none() {
                self.page = Page::Kube(Part::Pods);
            }
            pod
        } else {
            None
        };
        let known_as = |its: &Pod| format!("{}/{}", its.space, its.name);
        let of_log = pod.filter(|_| self.view == View::Log);
        let runs = of_log.is_some_and(|its| its.state == "Running");
        let again = runs && self.pod_log.as_ref().is_some_and(|(_, feed)| over(feed) && feed.failure().is_none());
        if again || self.pod_log.as_ref().map(|(name, _)| name) != of_log.map(known_as).as_ref() {
            self.pod_log = of_log.map(|its| (known_as(its), self.host.follow_pod(&server, its)));
        }
        let of_about = pod.filter(|_| self.view != View::Log);
        let state = of_about.map(|its| format!("{} {} {} {}", known_as(its), its.state, its.ready, its.restarts));
        if self.pod_about.as_ref().map(|(state, _)| state) != state.as_ref() {
            let ask = |its: &Pod| {
                let command = ["kubectl", "describe", "pod", &its.name, "--namespace", &its.space];
                self.host.answer(&server, &command)
            };
            self.pod_about = state.zip(of_about.map(ask));
        }
    }

    fn forget_kube(&mut self) {
        (self.pod_log, self.pod_about) = (None, None);
        (self.types, self.objects, self.object) = (None, None, None);
    }

    fn forget_docker(&mut self) {
        (self.container_logs, self.inspected, self.sizes) = (None, None, None);
        (self.inside, self.builds, self.build_log) = (None, None, None);
    }

    /// Ends what only a window needs. The next one asks for it again.
    pub fn rest(&mut self) {
        self.docker = None;
        self.forget_docker();
        self.kube = None;
        self.forget_kube();
        self.pick = Box::new(|_| {});
    }

    fn remember(&mut self, docker: &Docker) {
        let now = Instant::now();
        self.used.retain(|id, _| docker.containers.iter().any(|its| its.id == *id));
        for container in &docker.containers {
            let samples = self.used.entry(container.id.clone()).or_default();
            if container.runs() {
                Sample { at: now, load: container.load, held: container.held }.add_to(samples);
            } else {
                samples.clear();
            }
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
        (self.inspected, self.inside) = (None, None);
        if job.all.iter().any(|work| matches!(work, Work::Order(order) if order.what == BUILDS)) {
            self.builds = None;
        }
        if machine == ITSELF {
            self.newest = done.is_ok() && job.all == [Work::Update];
        }
        if machine == ITSELF || job.all.iter().any(|work| matches!(work, Work::Qemu(_))) {
            self.host.learn_about();
        }
        if done.is_ok() {
            self.switched(&machine, &job.all);
            match machine.split_once(NEW) {
                Some((_, "docker")) => self.docker = None,
                Some((_, "kubernetes")) => self.kube = None,
                _ => {}
            }
        }
        let failure = match done {
            Ok(()) => job.warning.map(|text| Failure { text, ..Failure::default() }),
            Err(notice) => {
                let said = |its: &&Machine| notice.text.contains(&*its.folder.to_string_lossy());
                let of = self.machines.iter().flatten().find(said).map(|its| its.name.clone());
                let mut text = notice.say(&machine).unwrap_or_default();
                if let Some(about) = job.all.last().and_then(Work::about) {
                    text = format!("{about}：{text}");
                }
                let made = self.find(&machine).is_some();
                // A machine that is there cannot be made again.
                let again = job.all.into_iter().filter(|work| !(made && matches!(work, Work::New(_)))).collect();
                Some(Failure { text, again, code: notice.code, of })
            }
        };
        let from_menu = self.from_menu.remove(&machine);
        if let Some(failure) = failure {
            self.failed_from_menu = from_menu.then(|| machine.clone());
            self.failures.insert(machine, failure);
        }
        self.stay_on_a_page();
    }

    /// vm.exe tells what a machine has up to a second later. Until then the page would offer the same again.
    fn switched(&mut self, machine: &str, all: &[Work]) {
        let Some(its) = self.machines.iter_mut().flatten().find(|its| its.name == machine) else { return };
        for work in all {
            match work {
                Work::Docker(on) => {
                    (its.docker, its.docker_installed) = (*on, true);
                    its.kubernetes &= *on || !its.cluster.is_empty();
                }
                Work::Kubernetes(on) => {
                    (its.docker, its.kubernetes) = (its.docker || *on, *on);
                    (its.docker_installed, its.kubernetes_installed) = (true, true);
                }
                Work::Nodes(nodes) => {
                    (its.docker, its.kubernetes, its.kubernetes_nodes) = (true, true, *nodes);
                    (its.docker_installed, its.kubernetes_installed) = (true, true);
                }
                Work::NoKubernetes => {
                    (its.kubernetes, its.kubernetes_installed, its.kubernetes_nodes) = (false, false, 0);
                }
                _ => {}
            }
        }
    }

    pub fn start(&mut self, machine: &str, work: Work) {
        self.start_all(machine, vec![work]);
    }

    /// A name for a job that is done next to all others in a machine, also to those about the same thing.
    pub fn new_job(&self, machine: &str, what: &str) -> String {
        let names = (1..).map(|number| format!("{machine}/{NEW}{what} {number}"));
        names.into_iter().find(|job| !self.jobs.contains_key(job)).unwrap_or_default()
    }

    /// Whether a file is being written that only this program gives its name when it is complete.
    pub fn is_saving(&self) -> bool {
        let saves = |work: &Work| matches!(work, Work::Order(Order { file: Some(Through::To(_)), .. }));
        self.jobs.values().flat_map(|job| &job.all).any(saves)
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
        let text = all[0].begin();
        let job = Job { all, text, percent: None, since: Instant::now(), warning: None };
        self.jobs.insert(machine.into(), job);
    }

    pub fn start_from_menu(&mut self, machine: String, work: Work) {
        self.start(&machine, work);
        self.from_menu.insert(machine);
    }

    pub fn stay(&mut self, stays: bool) {
        self.failures.remove(ITSELF);
        match self.host.keep_stays(stays) {
            Ok(()) => self.stays = stays,
            Err(why) => {
                let text = format!("沒辦法儲存設定：{why}");
                self.failures.insert(ITSELF.into(), Failure { text, ..Failure::default() });
            }
        }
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

    /// The names and the systems of all machines, also of those that are being made.
    fn listed(&self) -> Vec<(String, String)> {
        let there = self.machines.iter().flatten().map(|machine| (machine.name.clone(), machine.system.clone()));
        there.chain(self.coming().into_iter().map(|(name, system)| (name, system.to_string()))).collect()
    }

    /// The menu of the icon in the taskbar.
    pub fn menu(&self) -> Vec<Item> {
        let machine = |(name, _): (String, String)| {
            let state = self.state(&name, look::of(Theme::Dark)).0;
            let text = format!("{name} · {state}");
            match self.find(&name) {
                Some(machine) if !self.jobs.contains_key(&name) => {
                    let (what, work) = other_power(machine);
                    Item { text: format!("{text}\t{what}"), choice: Some(Choice::Do(name, work)) }
                }
                _ => Item { text, choice: None },
            }
        };
        let mut menu: Vec<Item> = self.listed().into_iter().map(machine).collect();
        if !menu.is_empty() {
            menu.push(Item { text: String::new(), choice: None });
        }
        menu.push(Item { text: "開啟視窗".into(), choice: Some(Choice::Open) });
        menu.push(Item { text: "結束".into(), choice: Some(Choice::Quit) });
        menu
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
            Some(machine) if machine.power == Power::Starting => ("正在開機".into(), Some(look.accent)),
            Some(machine) if machine.power == Power::On => ("執行中".into(), Some(look.good)),
            _ => ("已關機".into(), None),
        }
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        self.hear();
        self.look_at_computer(ui);
        self.follow_docker();
        self.follow_kube();
        if !matches!(self.page, Page::Docker(_)) {
            self.chosen = None;
        }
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
                Page::Docker(shelf) => self.docker_page(ui, shelf),
                Page::Container(id) => self.container_page(ui, &id),
                Page::Project(name) => self.project_page(ui, &name),
                Page::Build(id, name) => self.build_page(ui, &id, &name),
                Page::Run => self.run_page(ui),
                Page::Kube(part) => self.kube_page(ui, part),
                Page::Pod(space, name) => self.pod_page(ui, &space, &name),
                Page::Objects(of) => self.objects_page(ui, &of),
                Page::Object(of, space, name) => self.object_page(ui, &of, &space, &name),
                Page::Cluster => self.cluster_page(ui),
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
            if look::shelf(ui, icon::SETTINGS, "設定", None, self.page == Page::Settings).clicked() {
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
                let area = egui::ScrollArea::vertical().id_salt("list").auto_shrink(false);
                let out = area.show(ui, |ui| self.list(ui));
                if out.content_size.y > out.inner_rect.height() + 1.0 {
                    let y = out.inner_rect.bottom() + GAP / 2.0;
                    ui.painter().hline(ui.max_rect().x_range(), y, egui::Stroke::new(1.0_f32, look(ui).line));
                }
            });
        });
    }

    fn list(&mut self, ui: &mut Ui) {
        for (name, system) in self.listed() {
            let (state, color) = self.state(&name, look(ui));
            let open = matches!(&self.page, Page::Machine(shown, _) if *shown == name);
            let cluster = self.find(&name).map(|its| its.cluster.as_str()).filter(|cluster| !cluster.is_empty());
            let what = cluster.map_or_else(|| system_name(&system).into(), |cluster| format!("叢集 {cluster}"));
            let about = if self.jobs.contains_key(&name) { state } else { format!("{what} · {state}") };
            if entry(ui, &name, &about, Some(color), open).clicked() && !open {
                self.page = Page::Machine(name, Tab::Overview);
            }
        }
        if self.docker_machine().is_some() {
            self.shelves(ui);
        }
        if self.machines.is_some() {
            ui.add_space(12.0);
            let of_kube = matches!(self.page, Page::Kube(_) | Page::Pod(..) | Page::Objects(_) | Page::Object(..));
            let open = of_kube || self.page == Page::Cluster;
            if look::shelf(ui, icon::KUBERNETES, "Kubernetes", None, open).clicked() {
                self.search.clear();
                self.page = Page::Kube(Part::Workloads);
            }
        }
    }

    fn is_open(&self, shelf: Shelf) -> bool {
        match &self.page {
            Page::Docker(open) => *open == shelf,
            Page::Container(_) | Page::Project(_) | Page::Run => shelf == Shelf::Containers,
            Page::Build(..) => shelf == Shelf::Builds,
            _ => false,
        }
    }

    fn shelves(&mut self, ui: &mut Ui) {
        let Some((shown, has_docker)) = self.docker_machine().map(|its| (its.name.clone(), its.docker)) else { return };
        let can_be_shown = self.machines.iter().flatten().filter(|its| its.docker || its.name == shown);
        let can_be_shown: Vec<String> = can_be_shown.map(|its| its.name.clone()).collect();
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.set_min_height(look::HEIGHT);
            ui.add_space(12.0);
            ui.label(RichText::new("Docker").family(look::bold()).size(15.0));
            if can_be_shown.len() < 2 {
                return;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let of = look::chooser(ui, &shown);
                egui::Popup::menu(&of).show(|ui| {
                    for name in &can_be_shown {
                        if button(ui, Kind::Quiet, name).clicked() {
                            self.docker_of = Some(name.clone());
                            self.page = Page::Docker(Shelf::Containers);
                            ui.close();
                        }
                    }
                });
            });
        });
        let docker = self.docker().filter(|docker| docker.on);
        for shelf in Shelf::ALL {
            if !has_docker && shelf != Shelf::Containers {
                break;
            }
            let open = self.is_open(shelf);
            let count = docker.as_ref().and_then(|docker| shelf.count(docker));
            if look::shelf(ui, shelf.icon(), shelf.name(), count, open).clicked() {
                self.search.clear();
                self.chosen = None;
                self.page = Page::Docker(shelf);
            }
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
        let is_node = |name: &str| self.find(name).is_some_and(|its| !its.cluster.is_empty());
        let (heading, text, yes) = match &question {
            Question::Delete(name) if is_node(name) => {
                let text = "裡面所有的檔案都會一起刪掉，救不回來。它的叢集會少一個節點。";
                (format!("要刪除 {name} 嗎？"), text, "刪除")
            }
            Question::Delete(name) => (format!("要刪除 {name} 嗎？"), "裡面所有的檔案都會一起刪掉，救不回來。", "刪除"),
            Question::Cut(name) => {
                (format!("要強制關機 {name} 嗎？"), "就像直接拔掉電源，還沒存的檔案會不見。", "強制關機")
            }
            Question::Sure { heading, text, yes, .. } => (heading.clone(), text.as_str(), *yes),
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
                let row = vec2(ui.available_width(), look::HEIGHT);
                ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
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
            Question::Sure { job, work, .. } if sure => self.start_all(&job, work),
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
            if self.find(name).is_some()
                && let Page::Machine(_, tab) = &mut self.page
            {
                choice(ui, &TABS, tab);
            }
        });
    }

    fn actions(&mut self, ui: &mut Ui, machine: &Machine, busy: bool) {
        let (name, on) = (machine.name.clone(), machine.power != Power::Off);
        let more = icon_button(ui, icon::MORE, "更多");
        egui::Popup::menu(&more).show(|ui| {
            ui.set_min_width(180.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add_enabled_ui(on && !busy, |ui| {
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
        let (text, work) = other_power(machine);
        let kind = if on { Kind::Plain } else { Kind::Main };
        ui.add_enabled_ui(!busy, |ui| {
            if button_with(ui, kind, icon::POWER, text).clicked() {
                self.start(&name, work);
            }
        });
        let open = |ui: &mut Ui| button_with(ui, Kind::Main, icon::SHELL, "開啟終端機").clicked();
        if on
            && ui.add_enabled_ui(machine.power != Power::Starting, open).inner
            && let Err(why) = host::open_shell(&self.host.program, &name, None)
        {
            let text = format!("沒辦法開啟終端機：{why}");
            self.failures.insert(name, Failure { text, ..Failure::default() });
        }
    }
}

/// Whether it is time to ask again.
pub fn over<T>(feed: &Feed<T>) -> bool {
    const PAUSE: Duration = Duration::from_secs(3);
    feed.ended() && feed.since.elapsed() > PAUSE
}

/// What switches a machine off or on, whichever it is not.
fn other_power(machine: &Machine) -> (&'static str, Work) {
    if machine.power == Power::Off { ("開機", Work::Start) } else { ("關機", Work::Stop) }
}

pub const USER: &str = "dev";

pub fn blank() -> New {
    let size = Size { cpus: 2, memory: 2048, disk: 20 };
    New { system: SYSTEMS[0].0, name: String::new(), user: String::new(), size, script: String::new() }
}
