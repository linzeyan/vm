//! The pages of Kubernetes, which is in a machine alone or in a cluster of several.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use egui::{Align, Align2, Color32, Frame, Label, Layout, Margin, RichText, Slider, Ui};

use crate::app::{App, Page, Pick, Question, USER, View};
use crate::docker::{
    BUTTONS, Click, NEW, STARTS, ago, buttons_in, count, file_name, invite, invite_with, order, order_with, plain_tile,
    short, space, state_dot, table, tail, tile_at, top, two_lines, whole,
};
use crate::host::{
    self, Cluster, Feed, Kube, Machine, New, Node, Pod, Power, SYSTEMS, Service, Size, Through, Work, Workload,
};
use crate::look::{
    self, GAP, Kind, Look, button, button_with, card, choice, chooser, dim, field, icon, icon_button, line, look, page,
    row, switch, tile_of, title, words,
};
use crate::pages::{LEAST_DISK, gigabytes, heading, name_problem, paper, problem, sizes, slide};

/// Where a Kubernetes is.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// Whether this is the name of a cluster, or of a machine.
    pub cluster: bool,
    pub name: String,
}

const CLUSTER: &str = "cluster:";

impl Place {
    pub fn cluster(name: &str) -> Self {
        Self { cluster: true, name: name.into() }
    }

    pub fn alone(name: &str) -> Self {
        Self { cluster: false, name: name.into() }
    }

    /// The name of the job that changes all of it.
    pub fn job(&self) -> String {
        if self.cluster { format!("{CLUSTER}{}", self.name) } else { self.name.clone() }
    }
}

/// A kind of thing that Kubernetes has.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Workloads,
    Pods,
    Services,
    Nodes,
    All,
}

const PARTS: [(Part, &str); 5] = [
    (Part::Workloads, "工作負載"),
    (Part::Pods, "Pod"),
    (Part::Services, "服務"),
    (Part::Nodes, "節點"),
    (Part::All, "所有資源"),
];
const VIEWS: [(View, &str); 2] = [(View::Log, "記錄"), (View::Info, "狀況")];
const MOST_NODES: u32 = 10;
/// How wide a page is that has room for the parts and the search next to each other.
const BOTH_IN_ONE_LINE: f32 = 640.0;
/// How many MB are downloaded for Kubernetes in a machine, for one in containers, and for Docker before it.
const DOWNLOADS: [u32; 3] = [120, 130, 110];
const WAYS: [(bool, &str); 2] = [(false, "同一台虛擬機"), (true, "每個節點一台虛擬機")];

/// The machine for a cluster whose nodes are containers.
pub struct Together {
    /// Empty for a new one.
    pub machine: Option<String>,
    /// Of the new one.
    pub size: Size,
}

impl Default for Together {
    fn default() -> Self {
        Self { machine: None, size: Size { cpus: 2, memory: 4096, disk: 40 } }
    }
}

pub fn blank() -> Cluster {
    let size = Size { cpus: 1, memory: 3072, disk: 20 };
    Cluster { name: String::new(), nodes: 3, machines: Vec::new(), system: SYSTEMS[0].0, size }
}

/// What Kubernetes calls the state of a pod, for people, and the colour of its dot.
fn state_of(pod: &Pod, look: &Look) -> (String, Option<Color32>) {
    let (text, color) = match pod.state.as_str() {
        "Running" if (pod.ready as usize) < pod.containers.len() => ("還沒準備好", Some(look.warn)),
        "Running" => ("執行中", Some(look.good)),
        "Completed" | "Succeeded" => ("已完成", None),
        "Pending" => ("等待節點", Some(look.warn)),
        "ContainerCreating" | "PodInitializing" | "Initializing" => ("正在準備", Some(look.accent)),
        "Terminating" => ("正在結束", Some(look.accent)),
        "CrashLoopBackOff" => ("一直結束，等一下會再啟動", Some(look.bad)),
        "ErrImagePull" | "ImagePullBackOff" | "InvalidImageName" => ("下載不到映像檔", Some(look.bad)),
        "Evicted" => ("節點的資源不夠，被移走了", Some(look.bad)),
        "OOMKilled" => ("記憶體用太多，被停掉了", Some(look.bad)),
        "Error" | "Failed" => ("失敗", Some(look.bad)),
        other => return (other.into(), Some(look.warn)),
    };
    (text.into(), color)
}

/// What the picture of a pod is for: the same as that of its workload, if it has one.
fn picture_of<'a>(pod: &'a Pod, kube: &'a Kube) -> &'a str {
    let of = |its: &&Workload| {
        its.space == pod.space && pod.name.strip_prefix(&its.name).is_some_and(|rest| rest.starts_with('-'))
    };
    let workload = kube.workloads.iter().filter(of).max_by_key(|its| its.name.len());
    let image = workload.and_then(|its| its.images.first()).map(|image| short(image));
    image.or(pod.containers.first().map(String::as_str)).unwrap_or_default()
}

fn kind_of(workload: &Workload) -> &'static str {
    match workload.kind.as_str() {
        "statefulset" => "StatefulSet",
        "daemonset" => "DaemonSet",
        _ => "Deployment",
    }
}

/// Whether Kubernetes itself needs what is in this namespace.
pub fn is_own(space: &str) -> bool {
    space.starts_with("kube-")
}

/// A line of a table, with a dot if it has a state, and the place for its buttons. Returns whether the user opens it.
pub fn item(
    ui: &mut Ui,
    id: &str,
    picture: Result<&str, &str>,
    state: Option<Option<Color32>>,
    words_of: [&str; 3],
    opens: bool,
) -> (bool, Ui) {
    item_with(ui, id, picture, state, words_of, opens, BUTTONS)
}

/// `wide` is the place for its buttons.
pub fn item_with(
    ui: &mut Ui,
    id: &str,
    picture: Result<&str, &str>,
    state: Option<Option<Color32>>,
    words_of: [&str; 3],
    opens: bool,
    wide: f32,
) -> (bool, Ui) {
    let [name, about, value] = words_of;
    let (rect, response) = space(ui, id, name, if opens { Click::Opens } else { Click::Nothing });
    let tile = tile_at(rect, rect.left() + 12.0);
    match picture {
        Ok(kind) => tile_of(ui, tile, kind),
        Err(icon) => plain_tile(ui, tile, icon),
    }
    if let Some(color) = state {
        state_dot(ui, rect, tile, color);
    }
    let ends = rect.right() - 12.0 - wide - if wide > 0.0 { 16.0 } else { 4.0 };
    words(ui, egui::pos2(ends, rect.center().y), Align2::RIGHT_CENTER, value, look::Words::Plain, 90.0);
    two_lines(ui, tile.right() + 12.0, ends - 100.0, rect.center().y, name, about);
    (response.clicked(), buttons_in(ui, rect, id, wide))
}

impl App {
    /// All that there are, also those that are being made.
    pub fn places(&self) -> Vec<Place> {
        let all = || self.machines.iter().flatten();
        let mut clusters: BTreeSet<&str> = all().map(|its| its.cluster.as_str()).collect();
        clusters.extend(self.jobs.keys().chain(self.failures.keys()).filter_map(|job| job.strip_prefix(CLUSTER)));
        clusters.remove("");
        let comes = |name: &str| {
            let begun = self.jobs.get(name).map(|job| &job.all);
            let failed = self.failures.get(name).map(|failure| &failure.again);
            let mut all = begun.into_iter().chain(failed).flatten();
            all.any(|work| matches!(work, Work::Kubernetes(true) | Work::Nodes(_)))
        };
        let alone = all().filter(|its| its.cluster.is_empty() && (its.kubernetes || comes(&its.name)));
        // A machine that is made for it is not there yet.
        let new = self.jobs.keys().chain(self.failures.keys()).filter(|job| self.find(job).is_none() && comes(job));
        let alone: BTreeSet<&str> = alone.map(|its| its.name.as_str()).chain(new.map(String::as_str)).collect();
        clusters.into_iter().map(Place::cluster).chain(alone.into_iter().map(Place::alone)).collect()
    }

    /// The one that is shown: what the user chose, or the first that is on.
    pub fn place(&self) -> Option<Place> {
        let all = self.places();
        let chosen = all.iter().find(|place| self.kube_of.as_ref() == Some(place));
        let on = || all.iter().find(|place| self.server(place).is_some_and(|its| its.power == Power::On));
        chosen.or_else(on).or(all.first()).cloned()
    }

    pub fn members(&self, place: &Place) -> Vec<&Machine> {
        let is = |its: &&Machine| if place.cluster { its.cluster == place.name } else { its.name == place.name };
        self.machines.iter().flatten().filter(is).collect()
    }

    /// The machine that answers for it.
    pub fn server(&self, place: &Place) -> Option<&Machine> {
        self.members(place).into_iter().find(|its| its.kubernetes)
    }

    /// What it says, if it can be shown. If not, the page says what to do.
    pub fn ready_kube(&mut self, ui: &mut Ui) -> Option<(Place, Machine, Arc<Kube>)> {
        let place = self.place();
        let server = place.as_ref().and_then(|place| self.server(place)).cloned();
        let kube = self.kube();
        if let Some((place, server)) = place.as_ref().zip(server.as_ref())
            && let Some(kube) = kube.clone().filter(|kube| kube.on)
        {
            return Some((place.clone(), server.clone(), kube));
        }
        whole(ui, |ui| {
            let Some(place) = place else {
                self.no_kube(ui);
                return;
            };
            self.top_of_kube(ui, &place, String::new(), None);
            let (job, name) = (place.job(), &place.name);
            self.news(ui, &job);
            if self.jobs.contains_key(&job) || self.failures.contains_key(&job) {
                return;
            }
            let Some(server) = server else {
                let about = "還在建立的話，做完後這裡會自己更新。如果停了，可以接著做，已經做好的部分會留著。";
                if invite(ui, &format!("叢集 {name} 還沒有做完"), about, "接著建立…") {
                    self.grow_cluster(&place);
                }
                return;
            };
            match (server.power, kube) {
                (Power::Off, _) => {
                    let about = if place.cluster {
                        "會一起打開它的每一台虛擬機。"
                    } else {
                        "開機後 Kubernetes 會自己啟動。"
                    };
                    if invite(ui, &format!("{name} 沒有開機"), about, "開機") {
                        self.switch_place(&place, true);
                    }
                }
                (Power::Starting, _) => drop(invite(ui, "正在開機…", "", "")),
                (Power::Full, _) => {
                    let about = "C 槽滿了。清出空間後會自己繼續。";
                    invite(ui, &format!("{} 暫停中", server.name), about, "");
                }
                (Power::On, None) => drop(invite(ui, "正在讀取…", "", "")),
                (Power::On, Some(_)) if self.kube.as_ref().is_some_and(|(_, feed)| feed.quiet() < STARTS * 6) => {
                    invite(ui, "正在等 Kubernetes 啟動…", "", "");
                }
                (Power::On, Some(_)) => {
                    let job = format!("{}/{NEW}kubernetes", server.name);
                    self.news(ui, &job);
                    let about = "可以重新啟動它。執行中的 Pod 會繼續。";
                    if !self.jobs.contains_key(&job) && invite(ui, "Kubernetes 沒有回應", about, "重新啟動 Kubernetes")
                    {
                        let restart = match server.system.as_str() {
                            _ if server.kubernetes_nodes > 0 => "docker restart k3d-vm-server-0",
                            "alpine" => "sudo rc-service k3s restart",
                            _ => "sudo systemctl restart k3s",
                        };
                        self.start(&job, order("Kubernetes", "正在重新啟動 Kubernetes…", &[restart]));
                    }
                }
            }
        });
        None
    }

    fn no_kube(&mut self, ui: &mut Ui) {
        let all: Vec<_> = self.machines.iter().flatten().cloned().collect();
        if all.is_empty() {
            ui.heading("Kubernetes");
            let about = "叢集會自己新增需要的虛擬機。只要一個節點的話，先新增虛擬機，再回來啟用。";
            invite_with(ui, "Kubernetes 在虛擬機裡執行", about, |ui| {
                if button(ui, Kind::Main, "建立叢集…").clicked() {
                    self.new_cluster();
                }
                if button(ui, Kind::Plain, "新增虛擬機").clicked() {
                    self.page = Page::New;
                }
            });
            return;
        }
        let mut chosen = all.iter().position(|its| self.docker_of.as_ref() == Some(&its.name)).unwrap_or(0);
        let place = Place::alone(&all[chosen].name);
        let installed = all[chosen].kubernetes_installed;
        top(
            ui,
            "",
            "Kubernetes",
            |_| {},
            |ui| {
                self.switch_kube(ui, &place);
                if installed {
                    self.menu_of_place(ui, &place);
                }
            },
        );
        if all.len() > 1 {
            let names: Vec<_> = all.iter().enumerate().map(|(number, its)| (number, its.name.as_str())).collect();
            if choice(ui, &names, &mut chosen) {
                self.docker_of = Some(all[chosen].name.clone());
            }
        }
        let machine = &all[chosen];
        let name = &machine.name;
        let (title, more) = match machine.kubernetes_installed {
            true => (format!("{name} 的 Kubernetes 已停用"), "建立過的東西和資料都還在。"),
            false => (format!("在 {name} 啟用 Kubernetes"), "用 Docker 建立的映像檔，Kubernetes 可以直接用。"),
        };
        let about = needs(machine) + more;
        self.news(ui, name);
        let busy = self.jobs.contains_key(name);
        invite_with(ui, &title, &about, |ui| {
            ui.add_enabled_ui(!busy, |ui| {
                if button(ui, Kind::Main, "啟用 Kubernetes").clicked() {
                    self.kube_of = Some(Place::alone(name));
                    self.start(name, Work::Kubernetes(true));
                }
            });
            if button(ui, Kind::Plain, "建立叢集…").clicked() {
                self.new_cluster();
            }
            dim(ui, "叢集有好幾個節點，可以都在同一台虛擬機裡。");
        });
    }

    fn switch_place(&mut self, place: &Place, on: bool) {
        let work = match (place.cluster, on) {
            (true, on) => Work::OfCluster(place.name.clone(), if on { "start" } else { "stop" }),
            (false, true) => Work::Start,
            (false, false) => Work::Stop,
        };
        self.start(&place.job(), work);
    }

    /// `server` is there when Kubernetes answers.
    fn top_of_kube(&mut self, ui: &mut Ui, place: &Place, about: String, server: Option<&Machine>) {
        top(ui, "", "Kubernetes", count(about), |ui| {
            self.switch_kube(ui, place);
            self.menu_of_place(ui, place);
            let of = chooser(ui, &place.name);
            egui::Popup::menu(&of).show(|ui| {
                ui.set_min_width(180.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                for other in self.places() {
                    let members = self.members(&other);
                    let inside = members.first().map_or(0, |its| its.kubernetes_nodes);
                    let name = match other.cluster {
                        true => format!("{}（{} 台）", other.name, members.len()),
                        false if inside > 0 => format!("{}（{inside} 個節點）", other.name),
                        false => other.name.clone(),
                    };
                    if button(ui, Kind::Quiet, &name).clicked() {
                        self.kube_of = Some(other);
                        self.page = Page::Kube(Part::Workloads);
                        ui.close();
                    }
                }
                line(ui);
                if button_with(ui, Kind::Quiet, icon::ADD, "建立叢集…").clicked() {
                    self.new_cluster();
                    ui.close();
                }
            });
            let Some(server) = server else { return };
            if button(ui, Kind::Plain, "套用 YAML…").on_hover_text("kubectl apply").clicked() {
                (self.pick)(Pick::Yaml(server.name.clone()));
            }
        });
    }

    /// A cluster is on when its machines are.
    fn switch_kube(&mut self, ui: &mut Ui, place: &Place) {
        let server = self.server(place);
        if place.cluster && server.is_none() {
            return;
        }
        let is_on = server.is_some_and(|its| !place.cluster || its.power != Power::Off);
        let job = self.jobs.get(&place.job());
        let begun = job.into_iter().flat_map(|job| &job.all).find_map(|work| match work {
            Work::Kubernetes(on) => Some(*on),
            Work::Nodes(_) => Some(true),
            Work::OfCluster(_, what) => Some(*what == "start"),
            _ => None,
        });
        let on = begun.unwrap_or(is_on);
        let name =
            if place.cluster { format!("叢集 {}", place.name) } else { format!("{} 的 Kubernetes", place.name) };
        ui.add_enabled_ui(job.is_none(), |ui| {
            let what = if on { "停用" } else { "啟用" };
            let switch = look::main_switch(ui, on, "", &name);
            if !switch.on_hover_text(format!("{what} {name}")).clicked() {
                return;
            }
            match (place.cluster, on) {
                (true, true) => self.question = Some(self.ask_to_stop_cluster(place)),
                (true, false) => self.switch_place(place, true),
                (false, true) => self.question = Some(ask_to_stop(&place.name)),
                (false, false) => {
                    self.kube_of = Some(place.clone());
                    self.start(&place.name, Work::Kubernetes(true));
                }
            }
        });
    }

    fn ask_to_stop_cluster(&self, place: &Place) -> Question {
        let all: Vec<_> = self.members(place).iter().map(|its| its.name.as_str()).collect();
        Question::Sure {
            heading: format!("要停用叢集 {} 嗎？", place.name),
            text: format!("會把 {} 關機。裡面的東西都會留著，重新啟用時會一起開機。", all.join("、")),
            yes: "停用",
            job: place.job(),
            work: vec![Work::OfCluster(place.name.clone(), "stop")],
        }
    }

    fn menu_of_place(&mut self, ui: &mut Ui, place: &Place) {
        let members = self.members(place);
        let (on, off) =
            (members.iter().any(|its| its.power != Power::Off), members.iter().any(|its| its.power == Power::Off));
        let stay: Vec<_> = members.iter().filter(|its| !its.made).map(|its| its.name.clone()).collect();
        let go: Vec<_> = members.iter().filter(|its| its.made).map(|its| its.name.clone()).collect();
        let is_there = !members.is_empty() && !self.jobs.contains_key(&place.job());
        let installed = !place.cluster && members.iter().any(|its| its.kubernetes_installed);
        let more = icon_button(ui, icon::MORE, &format!("更多 {}", place.name));
        egui::Popup::menu(&more).show(|ui| {
            ui.set_min_width(180.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add_enabled_ui(is_there, |ui| {
                if off && button_with(ui, Kind::Quiet, icon::POWER, "開機").clicked() {
                    self.switch_place(place, true);
                    ui.close();
                }
                if on && button_with(ui, Kind::Quiet, icon::POWER, "關機").clicked() {
                    self.switch_place(place, false);
                    ui.close();
                }
                if place.cluster && button_with(ui, Kind::Quiet, icon::ADD, "增加節點…").clicked() {
                    self.grow_cluster(place);
                    ui.close();
                }
                if place.cluster && button_with(ui, Kind::Quiet, icon::DELETE, "刪除叢集…").clicked() {
                    self.question = Some(ask_for_cluster(place, &go, &stay));
                    ui.close();
                }
                if installed && button_with(ui, Kind::Quiet, icon::DELETE, "刪除 Kubernetes…").clicked() {
                    self.question = Some(Question::Sure {
                        heading: format!("要刪除 {} 的 Kubernetes 嗎？", place.name),
                        text: "會刪除裡面建立過的所有東西和資料，還有下載的檔案，救不回來。虛擬機和 Docker 自己的容器會留著。".into(),
                        yes: "刪除",
                        job: place.job(),
                        work: vec![Work::NoKubernetes],
                    });
                    ui.close();
                }
            });
        });
    }

    pub fn kube_page(&mut self, ui: &mut Ui, mut part: Part) {
        let Some((place, server, kube)) = self.ready_kube(ui) else { return };
        whole(ui, |ui| {
            let ready = kube.nodes.iter().filter(|node| node.ready).count();
            let about = match kube.nodes.len() {
                1 if ready == 1 => String::new(),
                all if all == ready => format!("{all} 個節點都正常"),
                all => format!("{all} 個節點，{ready} 個正常"),
            };
            self.top_of_kube(ui, &place, about, Some(&server));
            if place.cluster {
                self.news(ui, &place.job());
            }
            self.all_news(ui, &server.name);
            let before = part;
            let pods = kube.pods.iter().map(|its| &its.space);
            let workloads = kube.workloads.iter().map(|its| &its.space);
            let services = kube.services.iter().map(|its| &its.space);
            let spaced = !matches!(part, Part::Nodes | Part::All);
            let spaces = spaced.then(|| pods.chain(workloads).chain(services).collect());
            if ui.available_width() < BOTH_IN_ONE_LINE {
                choice(ui, &PARTS, &mut part);
                ui.horizontal(|ui| self.find_in(ui, spaces));
            } else {
                ui.horizontal(|ui| {
                    choice(ui, &PARTS, &mut part);
                    self.find_in(ui, spaces);
                });
            }
            if part != before {
                self.search.clear();
                self.page = Page::Kube(part);
            }
            match part {
                Part::Workloads => self.workloads(ui, &server, &kube),
                Part::Pods => self.pods(ui, &server, &kube),
                Part::Services => self.services(ui, &server, &kube),
                Part::Nodes => self.nodes(ui, &place, &server, &kube),
                Part::All => self.types(ui),
            }
        });
    }

    /// The search at the right, and the namespaces if there are any to choose from.
    pub fn find_in(&mut self, ui: &mut Ui, spaces: Option<BTreeSet<&String>>) {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let wide = (ui.available_width() - 150.0).clamp(90.0, 200.0);
            field(ui, &mut self.search, "搜尋名稱", wide, "搜尋");
            if let Some(spaces) = spaces {
                self.choose_space(ui, &spaces);
            }
        });
    }

    /// `all` are the namespaces that have something.
    fn choose_space(&mut self, ui: &mut Ui, all: &BTreeSet<&String>) {
        if !all.contains(&self.kube_space) {
            self.kube_space.clear();
        }
        const ALL: &str = "全部命名空間";
        let of = chooser(ui, if self.kube_space.is_empty() { ALL } else { &self.kube_space });
        egui::Popup::menu(&of).show(|ui| {
            ui.set_min_width(180.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            for (name, space) in std::iter::once((ALL, "")).chain(all.iter().map(|its| (its.as_str(), its.as_str()))) {
                if button(ui, Kind::Quiet, name).clicked() {
                    self.kube_space = space.into();
                    ui.close();
                }
            }
        });
    }

    /// Those that the user is looking for. What Kubernetes itself needs comes last.
    pub fn wanted<'a, T>(&self, all: &'a [T], name: impl Fn(&T) -> (&str, &str)) -> Vec<&'a T> {
        let search = self.search.trim().to_lowercase();
        let wanted = |its: &&T| {
            let (space, name) = name(its);
            (self.kube_space.is_empty() || space == self.kube_space) && name.to_lowercase().contains(&search)
        };
        let mut found: Vec<_> = all.iter().filter(wanted).collect();
        found.sort_by_key(|its| is_own(name(its).0));
        found
    }

    /// Another Kubernetes, or another namespace, can have a thing of the same name.
    pub fn where_is(&self, space: &str) -> String {
        self.place().map_or(String::new(), |place| {
            let of = if place.cluster { "叢集 " } else { " " };
            format!("它在{of}{} 的命名空間 {space}。", place.name)
        })
    }

    fn workloads(&mut self, ui: &mut Ui, server: &Machine, kube: &Kube) {
        let all = self.wanted(&kube.workloads, |its| (&its.space, &its.name));
        if all.is_empty() {
            dim(ui, "這裡沒有工作負載。用「套用 YAML…」建立，或在終端機裡用 kubectl。");
            return;
        }
        table(ui, "workloads", all.len(), |ui, number| {
            if let Some(number) = number {
                self.workload_line(ui, server, all[number]);
            }
        });
    }

    fn workload_line(&mut self, ui: &mut Ui, server: &Machine, its: &Workload) {
        let colors = look(ui);
        let (id, name) = (format!("{}/{}/{}", its.kind, its.space, its.name), &its.name);
        let job = format!("{}/{id}", server.name);
        let color = match () {
            _ if its.wanted == 0 => None,
            _ if its.ready >= its.wanted => Some(colors.good),
            _ => Some(colors.warn),
        };
        let first = match self.jobs.get(&job) {
            Some(job) => job.text.trim_end_matches('…').into(),
            None => format!("{} · {}", kind_of(its), its.space),
        };
        let images: Vec<_> = its.images.iter().map(|image| image.rsplit('/').next().unwrap_or(image)).collect();
        let about = format!("{first} · {}", images.join("、"));
        let image = its.images.first().map_or("", String::as_str);
        let value = if its.wanted == 0 { "已停止".into() } else { format!("{} / {}", its.ready, its.wanted) };
        let (opened, mut right) = item(ui, &id, Ok(short(image)), Some(color), [name, &about, &value], true);
        let ui = &mut right;
        let what = format!("{}/{name}", its.kind);
        let run = |begin: &str, words: &[&str]| {
            order(name, begin, &[&["kubectl"], words, &[&what, "--namespace", &its.space]].concat())
        };
        ui.add_enabled_ui(!self.jobs.contains_key(&job), |ui| {
            let more = icon_button(ui, icon::MORE, &format!("更多 {name}"));
            egui::Popup::menu(&more).show(|ui| {
                ui.set_min_width(180.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                if button_with(ui, Kind::Quiet, icon::RESTART, "重新啟動").clicked() {
                    self.start(&job, run("正在重新啟動…", &["rollout", "restart"]));
                    ui.close();
                }
                if button_with(ui, Kind::Quiet, icon::COPY, "複製名稱").clicked() {
                    ui.copy_text(name.clone());
                    ui.close();
                }
            });
            if icon_button(ui, icon::DELETE, &format!("刪除 {name}…")).clicked() {
                self.question = Some(Question::Sure {
                    heading: format!("要刪除 {name} 嗎？"),
                    text: format!("{}它的 Pod 會一起刪掉。服務、設定和資料會留著。", self.where_is(&its.space)),
                    yes: "刪除",
                    job: job.clone(),
                    work: vec![run("正在刪除…", &["delete", "--wait=false"])],
                });
            }
            if its.kind == "daemonset" {
                return;
            }
            let mut scale = |to: u32| {
                self.start(&job, run(&format!("正在調整成 {to} 個…"), &["scale", &format!("--replicas={to}")]));
            };
            if icon_button(ui, icon::ADD, &format!("{name} 多一個 Pod")).clicked() {
                scale(its.wanted + 1);
            }
            ui.add_enabled_ui(its.wanted > 0, |ui| {
                if icon_button(ui, icon::LESS, &format!("{name} 少一個 Pod")).clicked() {
                    scale(its.wanted - 1);
                }
            });
        });
        if opened {
            self.search.clone_from(name);
            self.page = Page::Kube(Part::Pods);
        }
    }

    fn pods(&mut self, ui: &mut Ui, server: &Machine, kube: &Kube) {
        let all = self.wanted(&kube.pods, |its| (&its.space, &its.name));
        if all.is_empty() {
            dim(ui, "這裡沒有 Pod。");
            return;
        }
        table(ui, "pods", all.len(), |ui, number| {
            let Some(its) = number.map(|number| all[number]) else { return };
            let (id, name) = (format!("pod/{}/{}", its.space, its.name), &its.name);
            let job = format!("{}/{id}", server.name);
            let (state, color) = state_of(its, look(ui));
            let node =
                if kube.nodes.len() > 1 && !its.node.is_empty() { format!(" · {}", its.node) } else { String::new() };
            let again =
                if its.restarts == 0 { String::new() } else { format!(" · 重新啟動 {} 次", its.restarts) };
            let about = format!("{state} · {}{node}{again}", its.space);
            let first = picture_of(its, kube);
            let (opened, mut right) = item(ui, &id, Ok(first), Some(color), [name, &about, &ago(its.created)], true);
            let ui = &mut right;
            ui.add_enabled_ui(!self.jobs.contains_key(&job), |ui| {
                if icon_button(ui, icon::DELETE, &format!("刪除 {name}…")).clicked() {
                    self.ask_all_of_pod(server, its);
                }
            });
            ui.add_enabled_ui(its.state == "Running", |ui| {
                if icon_button(ui, icon::SHELL, &format!("在 {name} 開啟終端機")).clicked() {
                    self.open_shell_in_pod(server, its);
                }
            });
            if opened {
                // Without a container that ran there is no log, but something that says why.
                self.view = if its.ready > 0 || its.restarts > 0 { View::Log } else { View::Info };
                self.open(Page::Pod(its.space.clone(), name.clone()));
            }
        });
    }

    fn ask_all_of_pod(&mut self, server: &Machine, its: &Pod) {
        let args = ["kubectl", "delete", "pod", &its.name, "--namespace", &its.space, "--wait=false"];
        self.question = Some(Question::Sure {
            heading: format!("要刪除 {} 嗎？", its.name),
            text: format!("{}屬於工作負載的 Pod 刪掉後，Kubernetes 會馬上再建立一個。", self.where_is(&its.space)),
            yes: "刪除",
            job: format!("{}/pod/{}/{}", server.name, its.space, its.name),
            work: vec![order(&its.name, "正在刪除…", &args)],
        });
    }

    fn open_shell_in_pod(&mut self, server: &Machine, its: &Pod) {
        let command = format!("kubectl exec -it --namespace {} {} --", its.space, its.name);
        self.open_shell_in(&server.name, &format!("pod/{}/{}", its.space, its.name), &its.name, &command);
    }

    fn services(&mut self, ui: &mut Ui, server: &Machine, kube: &Kube) {
        let all = self.wanted(&kube.services, |its| (&its.space, &its.name));
        if all.is_empty() {
            dim(ui, "這裡沒有服務。");
            return;
        }
        table(ui, "services", all.len(), |ui, number| {
            if let Some(number) = number {
                self.service_line(ui, server, all[number]);
            }
        });
    }

    fn service_line(&mut self, ui: &mut Ui, server: &Machine, its: &Service) {
        let (id, name) = (format!("service/{}/{}", its.space, its.name), &its.name);
        let job = format!("{}/{id}", server.name);
        let address = if server.names { its.address.as_str() } else { "" };
        let web = if address.is_empty() { String::new() } else { format!(" · {address}") };
        let about = format!("{} · {}{web}", its.kind, its.space);
        let ports: Vec<_> = its.ports.iter().map(u16::to_string).collect();
        let words_of = [name.as_str(), &about, &ports.join("、")];
        let (_, mut right) = item(ui, &id, Err(icon::NETWORK), None, words_of, false);
        let ui = &mut right;
        // Without the one that leads to Kubernetes itself nothing in it works.
        ui.add_enabled_ui(!self.jobs.contains_key(&job) && name != "kubernetes", |ui| {
            if icon_button(ui, icon::DELETE, &format!("刪除 {name}…")).clicked() {
                let args = ["kubectl", "delete", "service", name, "--namespace", &its.space, "--wait=false"];
                self.question = Some(Question::Sure {
                    heading: format!("要刪除服務 {name} 嗎？"),
                    text: format!("{}用這個名稱連線的程式會連不到。Pod 會留著。", self.where_is(&its.space)),
                    yes: "刪除",
                    job: job.clone(),
                    work: vec![order(name, "正在刪除…", &args)],
                });
            }
        });
        if address.is_empty() {
            return;
        }
        if icon_button(ui, icon::COPY, &format!("複製 {address}")).clicked() {
            ui.copy_text(format!("http://{address}"));
        }
        if icon_button(ui, icon::WEB, &format!("用瀏覽器開啟 {address}")).clicked() {
            host::open(&format!("http://{address}"));
        }
    }

    fn nodes(&mut self, ui: &mut Ui, place: &Place, server: &Machine, kube: &Kube) {
        let others = self.members(place).into_iter().filter(|its| its.name != server.name);
        let told = others.filter(|its| self.jobs.contains_key(&its.name) || self.failures.contains_key(&its.name));
        for name in told.map(|its| its.name.clone()).collect::<Vec<_>>() {
            title(ui, &name);
            self.news(ui, &name);
        }
        let all = self.found(&kube.nodes, |its| its.name.clone());
        table(ui, "nodes", all.len(), |ui, number| {
            if let Some(number) = number {
                self.node_line(ui, all[number]);
            }
        });
    }

    fn node_line(&mut self, ui: &mut Ui, its: &Node) {
        let (colors, machine) = (look(ui), self.find(&its.name).cloned());
        let off = machine.as_ref().is_some_and(|its| its.power == Power::Off);
        let (state, color) = match its.ready {
            true => ("正常", Some(colors.good)),
            false if off => ("沒有開機", None),
            false => ("沒有回應", Some(colors.warn)),
        };
        let what = if its.server { "主要節點" } else { "工作節點" };
        let about = format!("{state} · {what} · {} · {}", its.address, its.version);
        let value = format!("{} 核，{}", its.cpus, gigabytes(its.memory));
        let words_of = [its.name.as_str(), &about, &value];
        let (opened, mut right) = item(ui, &its.name, Err(icon::MACHINE), Some(color), words_of, machine.is_some());
        if off
            && let Some(machine) = &machine
            && !self.jobs.contains_key(&machine.name)
            && icon_button(&mut right, icon::POWER, &format!("把 {} 開機", its.name)).clicked()
        {
            self.start(&machine.name, Work::Start);
        }
        if opened {
            self.page = Page::Machine(its.name.clone(), crate::app::Tab::Overview);
        }
    }

    pub fn pod_page(&mut self, ui: &mut Ui, space: &str, name: &str) {
        let Some((_, server, kube)) = self.ready_kube(ui) else { return };
        let Some(its) = kube.pods.iter().find(|its| its.space == space && its.name == name) else { return };
        whole(ui, |ui| {
            let (state, color) = state_of(its, look(ui));
            let about = |ui: &mut Ui| look::chip(ui, &state, color);
            let back = top(ui, "回到 Pod", name, about, |ui| {
                let job = format!("{}/pod/{space}/{name}", server.name);
                ui.add_enabled_ui(!self.jobs.contains_key(&job), |ui| {
                    if icon_button(ui, icon::DELETE, &format!("刪除 {name}…")).clicked() {
                        self.ask_all_of_pod(&server, its);
                    }
                });
                if its.state == "Running" && button_with(ui, Kind::Main, icon::SHELL, "開啟終端機").clicked() {
                    self.open_shell_in_pod(&server, its);
                }
            });
            if back {
                self.page = Page::Kube(Part::Pods);
            }
            self.all_news(ui, &server.name);
            ui.horizontal(|ui| {
                choice(ui, &VIEWS, &mut self.view);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.view != View::Log && icon_button(ui, icon::RESTART, "重新整理").clicked() {
                        self.pod_about = None;
                    }
                });
            });
            if self.view == View::Info {
                if let Some((_, feed)) = &self.pod_about {
                    told(ui, feed, name, true);
                }
            } else if let Some((_, feed)) = &self.pod_log
                && tail(ui, &mut self.search_log, feed, name)
            {
                self.pod_log = None;
            }
        });
    }

    pub fn apply(&mut self, server: &str, from: PathBuf) {
        let name = file_name(&from);
        let begin = format!("正在套用 {name}…");
        let work = order_with(&name, &begin, &["kubectl", "apply", "--filename", "-"], Some(Through::From(from)));
        let job = self.new_job(server, &name);
        self.start(&job, work);
    }

    /// In the settings of a machine.
    pub fn kube_switch(&mut self, ui: &mut Ui, machine: &Machine, busy: bool) {
        let name = &machine.name;
        if !machine.cluster.is_empty() {
            let about = format!("它是叢集 {} 的節點。", machine.cluster);
            row(ui, "已經啟用", &about, |ui| {
                if button(ui, Kind::Plain, "看叢集").clicked() {
                    self.kube_of = Some(Place::cluster(&machine.cluster));
                    self.page = Page::Kube(Part::Nodes);
                }
            });
            return;
        }
        let (state, about) = match (machine.kubernetes, machine.kubernetes_installed) {
            (true, _) => ("已經啟用", "在左邊的「Kubernetes」管理，在終端機裡用 kubectl。".to_string()),
            (false, true) => ("已經停用", needs(machine)),
            (false, false) => ("沒有啟用", needs(machine)),
        };
        row(ui, state, &about, |ui| {
            ui.add_enabled_ui(!busy, |ui| {
                if machine.kubernetes {
                    if button(ui, Kind::Plain, "停用…").clicked() {
                        self.question = Some(ask_to_stop(name));
                    }
                } else if button(ui, Kind::Plain, "啟用 Kubernetes").clicked() {
                    self.kube_of = Some(Place::alone(name));
                    self.page = Page::Kube(Part::Workloads);
                    self.start(name, Work::Kubernetes(true));
                }
            });
        });
    }

    /// The names that vm.exe gives the machines that a new cluster still needs.
    fn to_be_made(&self, cluster: &str) -> Vec<String> {
        let its = &self.to_cluster;
        let missing = (its.nodes as usize).saturating_sub(its.machines.len());
        let names = (1..).map(|number| format!("{cluster}-{number}"));
        names.filter(|name| self.find(name).is_none()).take(missing).collect()
    }

    fn free_cluster_name(&self) -> String {
        let taken: Vec<_> = self.places().into_iter().filter(|its| its.cluster).map(|its| its.name).collect();
        let names = std::iter::once("kube".into()).chain((2..).map(|number| format!("kube{number}")));
        names.into_iter().find(|name| !taken.contains(name)).unwrap_or_default()
    }

    fn new_cluster(&mut self) {
        if self.grows().is_some() {
            self.to_cluster = blank();
        }
        self.page = Page::Cluster;
    }

    /// Goes on with a cluster that is not complete, or is to have more nodes.
    pub fn grow_cluster(&mut self, place: &Place) {
        let all = self.members(place);
        let blank = blank();
        let like = all.iter().find(|its| its.made);
        let system = like.and_then(|its| SYSTEMS.iter().find(|(system, ..)| *system == its.system));
        self.to_cluster = Cluster {
            name: place.name.clone(),
            nodes: (all.len() as u32).max(blank.nodes),
            machines: all.iter().map(|its| its.name.clone()).collect(),
            system: system.map_or(blank.system, |(system, ..)| system),
            size: like.map_or(blank.size, |its| its.size),
        };
        self.page = Page::Cluster;
    }

    /// The cluster that the page is about, if it is there already: only then its machines are among those of the page.
    fn grows(&self) -> Option<Place> {
        let its = &self.to_cluster;
        let of = |name: &String| self.find(name).is_some_and(|machine| machine.cluster == its.name);
        (!its.name.is_empty() && its.machines.iter().any(of)).then(|| Place::cluster(&its.name))
    }

    pub fn cluster_page(&mut self, ui: &mut Ui) {
        if self.apart || self.grows().is_some() {
            self.cluster_of_machines(ui);
        } else {
            self.cluster_in_one(ui);
        }
    }

    fn choose_way(&mut self, ui: &mut Ui) {
        choice(ui, &WAYS, &mut self.apart);
        let about = match self.apart {
            true => "比較像正式環境：關掉其中一台，就能看到叢集怎麼反應。每台都要佔自己的記憶體。",
            false => "每個節點是虛擬機裡的一個容器。建立得快，也最省記憶體。",
        };
        dim(ui, about);
        ui.add_space(GAP);
    }

    /// Why a machine cannot have a cluster of containers.
    fn no_room_for_cluster(&self, its: &Machine) -> Option<&'static str> {
        match () {
            _ if !its.cluster.is_empty() => Some("已經是叢集的節點"),
            _ if its.kubernetes_installed => Some("已經有 Kubernetes"),
            _ if self.jobs.contains_key(&its.name) => Some("正在忙別的事"),
            _ => None,
        }
    }

    fn cluster_in_one(&mut self, ui: &mut Ui) {
        let all: Vec<_> = self.machines.iter().flatten().cloned().collect();
        let can = |name: &String| all.iter().any(|its| its.name == *name && self.no_room_for_cluster(its).is_none());
        if !self.together.machine.as_ref().is_some_and(can) {
            self.together.machine = None;
        }
        let machine = self.together.machine.as_ref().and_then(|name| self.find(name)).cloned();
        let free = std::iter::once("kube".into()).chain((2..).map(|number| format!("kube{number}")));
        let free: String = free.into_iter().find(|name| !self.is_taken(name)).unwrap_or_default();
        let typed = self.to_cluster.name.clone();
        let name = machine.as_ref().map(|its| its.name.clone());
        let name = name.unwrap_or_else(|| if typed.is_empty() { free.clone() } else { typed });
        let taken = self.is_taken(&name).then_some("已經有這台虛擬機了。");
        let wrong = if machine.is_some() { None } else { taken.or_else(|| name_problem(&name)) };
        let bar = Frame::new().fill(look(ui).window).inner_margin(Margin::symmetric(28, 14));
        heading(ui, "建立叢集");
        egui::Panel::bottom("cluster").frame(bar).show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(wrong.is_none(), |ui| {
                    if button(ui, Kind::Main, "建立").clicked() {
                        self.make_cluster_in_one(name.clone());
                    }
                });
                if button(ui, Kind::Plain, "取消").clicked() {
                    self.page = Page::Kube(Part::Workloads);
                }
                let [_, own, docker] = DOWNLOADS;
                let size = own + if machine.as_ref().is_some_and(|its| its.docker_installed) { 0 } else { docker };
                let text = match &machine {
                    Some(its) => format!("會在 {} 裡下載約 {size} MB。", its.name),
                    None => format!("會新增虛擬機 {name}，在裡面下載約 {size} MB。"),
                };
                ui.add(Label::new(RichText::new(text).size(12.5).color(look(ui).dim)).wrap());
            });
        });
        page(ui, "cluster", |ui| {
            self.choose_way(ui);
            title(ui, "叢集");
            card(ui, |ui| {
                let about = match &machine {
                    Some(its) => {
                        let (system, memory) = (host::system_name(&its.system), gigabytes(its.size.memory));
                        format!("{system}，{} 核，{memory}。裡面原本的東西不會動。", its.size.cpus)
                    }
                    None => "為叢集新增一台，或選既有的。".into(),
                };
                const ONE_MORE: &str = "新增一台";
                row(ui, "虛擬機", &about, |ui| {
                    let of = chooser(ui, machine.as_ref().map_or(ONE_MORE, |its| &its.name));
                    egui::Popup::menu(&of).show(|ui| {
                        ui.set_min_width(180.0);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        if button_with(ui, Kind::Quiet, icon::ADD, ONE_MORE).clicked() {
                            self.together.machine = None;
                            ui.close();
                        }
                        for its in &all {
                            let why = self.no_room_for_cluster(its);
                            let name = why.map_or(its.name.clone(), |why| format!("{}（{why}）", its.name));
                            ui.add_enabled_ui(why.is_none(), |ui| {
                                if button(ui, Kind::Quiet, &name).clicked() {
                                    self.together.machine = Some(its.name.clone());
                                    ui.close();
                                }
                            });
                        }
                    });
                });
                if machine.is_none() {
                    line(ui);
                    row(ui, "名稱", "虛擬機的名稱。", |ui| {
                        field(ui, &mut self.to_cluster.name, &free, 240.0, "虛擬機的名稱");
                    });
                    if let Some(wrong) = wrong {
                        problem(ui, wrong);
                    }
                }
                line(ui);
                row(ui, "節點", "其中一個負責管理，也會執行 Pod。", |ui| {
                    let nodes = &mut self.to_cluster.nodes;
                    *nodes = (*nodes).clamp(2, MOST_NODES);
                    slide(ui, "節點", format!("{nodes} 個"), Slider::new(nodes, 2..=MOST_NODES));
                });
            });
            if machine.is_none() {
                title(ui, "新增的虛擬機");
                card(ui, |ui| {
                    self.choose_system(ui, "節點都在這台裡面。");
                    line(ui);
                    sizes(ui, &mut self.together.size, LEAST_DISK, self.cpus, self.memory);
                });
            }
        });
    }

    fn choose_system(&mut self, ui: &mut Ui, about: &str) {
        row(ui, "系統", about, |ui| {
            let of = chooser(ui, host::system_name(self.to_cluster.system));
            egui::Popup::menu(&of).show(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for (system, name, _) in SYSTEMS {
                    if button(ui, Kind::Quiet, name).clicked() {
                        self.to_cluster.system = system;
                        ui.close();
                    }
                }
            });
        });
    }

    fn make_cluster_in_one(&mut self, name: String) {
        let its = std::mem::replace(&mut self.to_cluster, blank());
        let together = std::mem::take(&mut self.together);
        let mut all = vec![Work::Nodes(its.nodes)];
        if together.machine.is_none() {
            let (user, script) = (USER.into(), String::new());
            all.insert(0, Work::New(New { system: its.system, name: name.clone(), user, size: together.size, script }));
        }
        self.start_all(&name, all);
        self.kube_of = Some(Place::alone(&name));
        self.page = Page::Kube(Part::Nodes);
    }

    /// Each node is a machine.
    fn cluster_of_machines(&mut self, ui: &mut Ui) {
        if let Some(all) = &self.machines {
            let its = &mut self.to_cluster;
            let can = |name: &String| {
                all.iter().any(|machine| {
                    machine.name == *name
                        && (machine.cluster == its.name || machine.cluster.is_empty() && !machine.kubernetes)
                })
            };
            its.machines.retain(can);
        }
        let grows = self.grows();
        heading(ui, &grows.as_ref().map_or("建立叢集".into(), |place| format!("叢集 {} 的節點", place.name)));
        let free = self.free_cluster_name();
        let typed = self.to_cluster.name.clone();
        let name = if typed.is_empty() { free.clone() } else { typed };
        let made = self.to_be_made(&name);
        let taken = self.places().contains(&Place::cluster(&name)).then_some("已經有這個叢集了。");
        let wrong = if grows.is_some() { None } else { taken.or_else(|| cluster_problem(&name)) };
        let there = self.to_cluster.machines.iter().filter_map(|name| self.find(name)).map(|its| its.size.memory);
        let memory = there.sum::<u32>() + made.len() as u32 * self.to_cluster.size.memory;
        let bar = Frame::new().fill(look(ui).window).inner_margin(Margin::symmetric(28, 14));
        egui::Panel::bottom("cluster").frame(bar).show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(wrong.is_none(), |ui| {
                    let begin = if grows.is_some() { "接著建立" } else { "建立" };
                    if button(ui, Kind::Main, begin).clicked() {
                        self.make_cluster(name.clone());
                    }
                });
                if button(ui, Kind::Plain, "取消").clicked() {
                    if grows.is_some() {
                        self.to_cluster = blank();
                    }
                    self.page = Page::Kube(Part::Workloads);
                }
                let new = if made.is_empty() {
                    "不會新增虛擬機".into()
                } else {
                    format!("會新增 {}", made.join("、"))
                };
                let text = format!("{new}。每台都用滿時，記憶體共 {}。", gigabytes(memory));
                if memory > self.memory {
                    let color = look(ui).warn;
                    let more = format!("{text}這台電腦只有 {}。", gigabytes(self.memory));
                    ui.add(Label::new(RichText::new(more).size(12.5).color(color)).wrap());
                } else {
                    ui.add(Label::new(RichText::new(text).size(12.5).color(look(ui).dim)).wrap());
                }
            });
        });
        page(ui, "cluster", |ui| {
            if grows.is_none() {
                self.choose_way(ui);
            }
            title(ui, "叢集");
            card(ui, |ui| {
                row(ui, "名稱", "新的虛擬機會用它開頭，例如 kube-1。", |ui| match &grows {
                    Some(place) => drop(ui.label(&place.name)),
                    None => drop(field(ui, &mut self.to_cluster.name, &free, 240.0, "叢集的名稱")),
                });
                if let Some(wrong) = wrong {
                    problem(ui, wrong);
                }
                line(ui);
                row(
                    ui,
                    "節點",
                    "每個節點是一台虛擬機。規格最高的那台負責管理，也會執行 Pod。",
                    |ui| {
                        let least = (self.to_cluster.machines.len() as u32).max(1);
                        let nodes = &mut self.to_cluster.nodes;
                        slide(ui, "節點", format!("{nodes} 台"), Slider::new(nodes, least..=MOST_NODES.max(least)));
                    },
                );
            });
            self.choose_members(ui);
            if made.is_empty() {
                return;
            }
            title(ui, "新增的虛擬機");
            card(ui, |ui| {
                self.choose_system(ui, "每一台都一樣。");
                line(ui);
                sizes(ui, &mut self.to_cluster.size, LEAST_DISK, self.cpus, self.memory);
            });
        });
    }

    /// Which machines that are there already become nodes.
    fn choose_members(&mut self, ui: &mut Ui) {
        let all: Vec<_> = self.machines.iter().flatten().cloned().collect();
        if all.is_empty() {
            return;
        }
        title(ui, "用既有的虛擬機");
        card(ui, |ui| {
            for (number, its) in all.iter().enumerate() {
                if number > 0 {
                    line(ui);
                }
                let can = its.cluster.is_empty() && !its.kubernetes;
                let about = match () {
                    _ if self.to_cluster.machines.contains(&its.name) && !can => "已經在這個叢集裡。".into(),
                    _ if !its.cluster.is_empty() => format!("已經是叢集 {} 的節點。", its.cluster),
                    _ if its.kubernetes => "它有自己的 Kubernetes。先停用，才能加入。".into(),
                    _ => format!(
                        "{}，{} 核，{}",
                        host::system_name(&its.system),
                        its.size.cpus,
                        gigabytes(its.size.memory)
                    ),
                };
                row(ui, &its.name, &about, |ui| {
                    let chosen = &mut self.to_cluster.machines;
                    let on = chosen.contains(&its.name);
                    ui.add_enabled_ui(can, |ui| {
                        if switch(ui, on, &format!("讓 {} 加入", its.name)).clicked() {
                            if on {
                                chosen.retain(|name| *name != its.name);
                            } else {
                                chosen.push(its.name.clone());
                            }
                            self.to_cluster.nodes = self.to_cluster.nodes.max(chosen.len() as u32);
                        }
                    });
                });
            }
        });
        ui.add_space(GAP / 2.0);
        dim(ui, "裡面原本的東西不會動，只會多裝 Kubernetes。不夠的節點才新增。");
    }

    fn make_cluster(&mut self, name: String) {
        let its = std::mem::replace(&mut self.to_cluster, blank());
        let place = Place::cluster(&name);
        self.start(&place.job(), Work::Cluster(Cluster { name, ..its }));
        self.kube_of = Some(place);
        self.page = Page::Kube(Part::Nodes);
    }
}

/// What kubectl says about something. The end of it is what happened to it.
pub fn told(ui: &mut Ui, feed: &Feed<Vec<u8>>, name: &str, from_the_end: bool) {
    if let Some(why) = feed.failure().and_then(|notice| notice.say("")) {
        problem(ui, &why);
        return;
    }
    let seen = feed.seen.lock().expect("no thread panics");
    let text = host::plain(&String::from_utf8_lossy(&seen));
    paper(ui).show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        if text.is_empty() {
            dim(ui, if feed.ended() { "讀不到它的狀況。" } else { "正在讀取…" });
            return;
        }
        let area = egui::ScrollArea::vertical().id_salt(("about", name)).auto_shrink(false);
        area.stick_to_bottom(from_the_end).show(ui, |ui| {
            ui.add(Label::new(RichText::new(text.trim_end()).monospace()).wrap().selectable(true));
        });
    });
}

fn cluster_problem(name: &str) -> Option<&'static str> {
    // Something like "-10" goes behind it for each machine.
    if name.len() > 29 {
        return Some("最多 29 個字，後面還要加上編號。");
    }
    name_problem(name)
}

/// What switching it on takes in this machine.
fn needs(machine: &Machine) -> String {
    let [own, _, before] = DOWNLOADS;
    let size = if machine.kubernetes_installed { 0 } else { own } + if machine.docker_installed { 0 } else { before };
    let download = match size {
        0 => "它還裝在這台裡面，不用再下載。".into(),
        size => format!("第一次會下載約 {size} MB，裝在這台裡面。"),
    };
    download + if machine.docker { "" } else { "Docker 會一起啟用。" }
}

fn ask_to_stop(machine: &str) -> Question {
    Question::Sure {
        heading: format!("要停用 {machine} 的 Kubernetes 嗎？"),
        text: "執行中的 Pod 會停止。下載的檔案、建立過的東西和資料都會留著，重新啟用時不用再下載。".into(),
        yes: "停用",
        job: machine.into(),
        work: vec![Work::Kubernetes(false)],
    }
}

/// `go` are the machines that are deleted with it, `stay` the others.
fn ask_for_cluster(place: &Place, go: &[String], stay: &[String]) -> Question {
    let first = if go.is_empty() {
        String::new()
    } else {
        format!("會刪除 {} 和裡面所有的檔案，救不回來。", go.join("、"))
    };
    let rest = if stay.is_empty() {
        String::new()
    } else {
        format!("{} 會留著，但裡面的 Kubernetes 和它的資料會移除。", stay.join("、"))
    };
    Question::Sure {
        heading: format!("要刪除叢集 {} 嗎？", place.name),
        text: first + &rest,
        yes: "刪除",
        job: place.job(),
        work: vec![Work::OfCluster(place.name.clone(), "rm")],
    }
}
