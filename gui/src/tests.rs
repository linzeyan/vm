//! The window with a vm.exe that is a shell script: it says what a test wants, and remembers what it was asked.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};

use egui::{Context, RawInput, Rect, Theme, ViewportId, accesskit::Role, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};

use crate::app::{App, Choice, Failure, Item, Page, Pick, Question, Shelf, Tab, View};
use crate::docker::{Sort, ToRun, read_mount, read_time, read_variable};
use crate::host::{Host, Power, Room, SYSTEMS, Tail, Wake, Work, plain, read_machines, read_objects, settings_file};
use crate::kinds::about_object;
use crate::kube::{Part, Place};
use crate::look;
use crate::pages::{name_problem, read_port, user_problem};

/// `machines` is what `watch` prints when it changes, `containers` and `kube` are the same for Docker and Kubernetes, and
/// `log` is of any container.
/// `do` runs for everything that is not a question.
const PROGRAM: &str = r#"#!/bin/sh
cd "$(dirname "$0")" || exit
[ "$1" = --json ] || exit 9
shift
follow() {
	exec 3<&0
	(cat <&3 >/dev/null; kill $$) &
	last=
	while :; do
		now=$(cat "$1")
		[ "$now" = "$last" ] || { printf '%s\n' "$now"; last=$now; }
		sleep 0.02
	done
}
case "$1 $3" in
"watch ")
	[ ! -e old ] || { echo '{"event":"error","code":"usage","text":"usage"}' >&2; exit 2; }
	follow machines ;;
"docker watch") follow containers ;;
"docker logs") follow log ;;
"kubernetes watch") follow kube ;;
"kubernetes kinds") follow kinds ;;
"kubernetes list") follow "$4" ;;
"kubernetes logs")
	printf '%s\n' "$*" >>asked
	follow log ;;
"run kubectl")
	case $4 in
	describe) cat about; exit ;;
	get)
		printf '%s\n' "$*" >>asked
		cat yaml
		exit ;;
	esac ;;
"docker files")
	printf '%s\n' "$*" >>asked
	case $5 in
	*.*) cat file ;;
	*) cat files ;;
	esac
	exit ;;
"run docker buildx history logs"*) cat build; exit ;;
"run docker")
	case "$4 $6" in
	inspect*) cat inspect; exit ;;
	"buildx ls") cat builds; exit ;;
	esac
	case $4 in
	system) echo '{"Volumes":[{"Name":"shop_data","Size":"48.2MB"},{"Name":"old","Size":"0B"}]}'; exit ;;
	esac ;;
esac
case $1 in
version) cat version; exit ;;
qemu) [ $# = 1 ] && { cat qemu; exit; } ;;
esac
printf '%s\n' "$*" >>asked
. ./do
"#;

const RUNNING: &str = r#"{"name":"dev","system":"ubuntu","state":"running","cpus":4,"memoryMB":4096,"usedGB":12.34,"diskGB":40,"drive":"V:",
"ready":true,"resized":false,"init":"done","docker":false,"dockerInstalled":false,"kubernetes":false,"kubernetesInstalled":false,"kubernetesNodes":0,"cluster":"","madeForCluster":false,"user":"me","script":"C:\\Users\\me\\setup.sh","folder":"FOLDER","load":37,"heldMB":2650,"ports":[
{"windows":3000,"machine":3000,"problem":"","added":false},{"windows":8080,"machine":80,"problem":"","added":true},
{"windows":5432,"machine":5432,"problem":"in use or reserved on Windows","added":false}]}"#;
const STOPPED: &str = r#"{"name":"build","system":"debian","state":"stopped","cpus":2,"memoryMB":2048,"usedGB":1.9,"diskGB":20,"drive":"",
"ready":false,"resized":false,"init":"","docker":false,"dockerInstalled":false,"kubernetes":false,"kubernetesInstalled":false,"kubernetesNodes":0,"cluster":"","madeForCluster":false,"user":"dev","script":"","folder":"FOLDER","ports":[]}"#;

const CONTAINERS: &str = r#"{"on":true,"containers":[
{"id":"aaa","name":"db","project":"","service":"","image":"postgres:18","imageID":"i2","created":1767000000,"state":"exited","exitCode":137,"load":0,"heldMB":0,"ports":[],"volumes":[],"networks":["bridge"],"address":"","pod":"","node":false},
{"id":"bbb","name":"web","project":"","service":"","image":"nginx:alpine","imageID":"i1","created":1767100000,"state":"running","exitCode":0,"load":3,"heldMB":45,"ports":[80,5432],"volumes":[],"networks":["bridge"],"address":"web.localhost","pod":"","node":false},
{"id":"ccc","name":"shop-api-1","project":"shop","service":"api","image":"ghcr.io/shop/api:2","imageID":"i3","created":1767100000,"state":"running","exitCode":0,"load":21,"heldMB":310,"ports":[3000],"volumes":[],"networks":["shop_default"],"address":"api.shop.localhost","pod":"","node":false},
{"id":"ddd","name":"shop-db-1","project":"shop","service":"db","image":"postgres:18","imageID":"i2","created":1767100000,"state":"running","exitCode":0,"load":4,"heldMB":128,"ports":[],"volumes":["shop_data"],"networks":["shop_default"],"address":"","pod":"","node":false},
{"id":"eee","name":"shop-job-1","project":"shop","service":"job","image":"ghcr.io/shop/api:2","imageID":"i3","created":1767100000,"state":"exited","exitCode":1,"load":0,"heldMB":0,"ports":[],"volumes":[],"networks":["shop_default"],"address":"","pod":"","node":false}],
"images":[{"id":"i1","names":["nginx:alpine"],"mb":74,"created":1766000000},{"id":"i2","names":["postgres:18"],"mb":468,"created":1765000000},
{"id":"i3","names":["ghcr.io/shop/api:2"],"mb":212,"created":1767000000},{"id":"i4","names":["busybox:latest","busybox:1.37"],"mb":4,"created":1727000000},{"id":"sha256:i5","names":[],"mb":212,"created":1766900000},{"id":"sha256:i6","names":["ghcr.io/shop/api"],"mb":211,"created":1766900000}],
"volumes":[{"name":"old","project":""},{"name":"shop_data","project":"shop"}],
"networks":[{"name":"bridge","driver":"bridge","subnet":"172.17.0.0/16","project":""},{"name":"host","driver":"host","subnet":"","project":""},{"name":"left","driver":"bridge","subnet":"172.19.0.0/16","project":""},{"name":"shop_default","driver":"bridge","subnet":"172.18.0.0/16","project":"shop"}]}"#;
const NO_CONTAINERS: &str = r#"{"on":true,"containers":[],"images":[],"volumes":[],"networks":[]}"#;

const INSPECT: &str = r#"[{"Id":"bbb","Created":"2026-01-01T00:00:00Z","Path":"/docker-entrypoint.sh","Args":["nginx","-g","daemon off;"],"State":{"StartedAt":"2026-01-01T00:00:01.5Z"},
"HostConfig":{"RestartPolicy":{"Name":"unless-stopped"}},"Config":{"Env":["TZ=Asia/Taipei","NGINX_VERSION=1.29.4"]},
"Mounts":[{"Type":"bind","Source":"/mnt/c/Users/me/site","Destination":"/usr/share/nginx/html","RW":false},{"Type":"volume","Name":"cache","Source":"/var/lib/docker/volumes/cache/_data","Destination":"/var/cache","RW":true}],
"NetworkSettings":{"Networks":{"bridge":{"IPAddress":"172.17.0.2"}},"Ports":{"80/tcp":[{"HostIp":"0.0.0.0","HostPort":"80"}],"443/tcp":null,"5432/tcp":[{"HostIp":"0.0.0.0","HostPort":"5432"}]}}}]"#;

const FILES: &str = r#"{"path":"/","folder":true,"bytes":0,"text":null,"entries":[
{"name":"etc","kind":"folder","to":"","bytes":4096,"changed":1767000000},{"name":"lib","kind":"folder","to":"usr/lib","bytes":7,"changed":1767000000},
{"name":"var","kind":"folder","to":"","bytes":4096,"changed":1767100000},{"name":"docker.sock","kind":"other","to":"","bytes":0,"changed":1767100000},
{"name":"entry point.sh","kind":"file","to":"","bytes":1620,"changed":1766000000},{"name":"it's.conf","kind":"file","to":"","bytes":0,"changed":1766000000}]}"#;
const FILE: &str = r#"{"path":"/etc/nginx.conf","folder":false,"entries":[],"bytes":5242880,"text":"user nginx;\nworker_processes auto;\n"}"#;

const BUILDS: &str = r#"{"cached_steps":3,"completed_at":"2026-12-31T21:40:08Z","created_at":"2026-12-31T21:38:03Z","name":"shop/api","ref":"default/default/b1","status":"Completed","total_steps":11}
{"cached_steps":0,"completed_at":"2026-12-31T21:30:04Z","created_at":"2026-12-31T21:30:01Z","name":"shop/web","ref":"default/default/b2","status":"Error","total_steps":4}
"#;

const KUBE: &str = r#"{"on":true,"nodes":[
{"name":"kube-1","ready":true,"server":true,"version":"v1.37.4+k3s1","address":"198.19.0.1","cpus":1,"memoryMB":2930},
{"name":"kube-2","ready":true,"server":false,"version":"v1.37.4+k3s1","address":"198.19.0.2","cpus":1,"memoryMB":2930},
{"name":"kube-3","ready":false,"server":false,"version":"v1.37.4+k3s1","address":"198.19.0.3","cpus":1,"memoryMB":2930}],
"workloads":[{"kind":"deployment","namespace":"kube-system","name":"coredns","ready":1,"wanted":1,"images":["rancher/mirrored-coredns-coredns:1.13.1"],"created":1767000000},
{"kind":"daemonset","namespace":"logs","name":"collector","ready":2,"wanted":3,"images":["fluent-bit:4.2"],"created":1767100000},
{"kind":"deployment","namespace":"shop","name":"api","ready":2,"wanted":2,"images":["ghcr.io/shop/api:2"],"created":1767100000},
{"kind":"statefulset","namespace":"shop","name":"db","ready":0,"wanted":1,"images":["postgres:18"],"created":1767100000},
{"kind":"deployment","namespace":"shop","name":"job","ready":0,"wanted":0,"images":["ghcr.io/shop/api:2"],"created":1767100000}],
"pods":[{"namespace":"kube-system","name":"coredns-56f6fc8fd7-7x2bq","state":"Running","ready":1,"containers":["coredns"],"restarts":0,"node":"kube-1","created":1767000000},
{"namespace":"logs","name":"collector-4kq2z","state":"Running","ready":1,"containers":["fluent-bit"],"restarts":0,"node":"kube-1","created":1767100000},
{"namespace":"shop","name":"api-7d9f8b6c5-k2v8x","state":"Running","ready":2,"containers":["api","proxy"],"restarts":3,"node":"kube-2","created":1767100000},
{"namespace":"shop","name":"api-7d9f8b6c5-w5m4n","state":"Running","ready":1,"containers":["api","proxy"],"restarts":0,"node":"kube-1","created":1767100000},
{"namespace":"shop","name":"db-0","state":"Pending","ready":0,"containers":["postgres"],"restarts":0,"node":"","created":1767100000}],
"services":[{"namespace":"default","name":"kubernetes","type":"ClusterIP","ports":[443],"address":""},
{"namespace":"shop","name":"api","type":"ClusterIP","ports":[80,8443],"address":"api.shop.k8s.localhost"},
{"namespace":"shop","name":"db","type":"ClusterIP","ports":[5432],"address":""}]}"#;
const NO_KUBE: &str = r#"{"on":false,"nodes":[],"workloads":[],"pods":[],"services":[]}"#;

const KINDS: &str = r#"[
{"name":"pods","kind":"Pod","group":"","namespaced":true,"count":5},
{"name":"configmaps","kind":"ConfigMap","group":"","namespaced":true,"count":3},
{"name":"namespaces","kind":"Namespace","group":"","namespaced":false,"count":6},
{"name":"nodes","kind":"Node","group":"","namespaced":false,"count":3},
{"name":"secrets","kind":"Secret","group":"","namespaced":true,"count":0},
{"name":"deployments.apps","kind":"Deployment","group":"apps","namespaced":true,"count":3},
{"name":"ingresses.networking.k8s.io","kind":"Ingress","group":"networking.k8s.io","namespaced":true,"count":0},
{"name":"storageclasses.storage.k8s.io","kind":"StorageClass","group":"storage.k8s.io","namespaced":false,"count":1},
{"name":"addons.k3s.cattle.io","kind":"Addon","group":"k3s.cattle.io","namespaced":true,"count":13},
{"name":"crontabs.stable.example.com","kind":"CronTab","group":"stable.example.com","namespaced":true,"count":2}]"#;
const CONFIGMAPS: &str = r#"{"columns":["Data","Note"],"objects":[
{"namespace":"kube-system","name":"coredns","created":1767000000,"cells":["2","<none>"]},
{"namespace":"shop","name":"settings","created":1767100000,"cells":["4",""]},
{"namespace":"shop","name":"kube-root-ca.crt","created":1767100000,"cells":["1","by Kubernetes"]}]}"#;
const YAML: &str =
    "apiVersion: v1\ndata:\n  TZ: Asia/Taipei\nkind: ConfigMap\nmetadata:\n  name: settings\n  namespace: shop\n";

/// What Kubernetes made in the Docker of its machine.
const OF_KUBERNETES: &str = r#"{"id":"kkk","name":"k8s_api_api-7d9f8b6c5-k2v8x_shop_1_0","project":"","service":"","image":"ghcr.io/shop/api:2","imageID":"i3","created":1767100000,"state":"running","exitCode":0,"load":2,"heldMB":90,"ports":[],"volumes":[],"networks":[],"address":"","pod":"shop/api-7d9f8b6c5-k2v8x/api","node":false},
{"id":"lll","name":"k8s_job_job-1_shop_1_0","project":"","service":"","image":"ghcr.io/shop/api:2","imageID":"i3","created":1767100000,"state":"exited","exitCode":0,"load":0,"heldMB":0,"ports":[],"volumes":[],"networks":[],"address":"","pod":"shop/job-1/job","node":false},"#;

/// A node of Kubernetes, and what sends the connections to it.
const NODES: &str = r#"{"id":"mmm","name":"k3d-vm-server-0","project":"","service":"","image":"rancher/k3s:v1.37.4-k3s1","imageID":"i7","created":1767100000,"state":"running","exitCode":0,"load":8,"heldMB":470,"ports":[],"volumes":["0123"],"networks":["k3d-vm"],"address":"","pod":"","node":true},
{"id":"nnn","name":"k3d-vm-agent-0","project":"","service":"","image":"rancher/k3s:v1.37.4-k3s1","imageID":"i7","created":1767100000,"state":"running","exitCode":0,"load":2,"heldMB":60,"ports":[],"volumes":[],"networks":["k3d-vm"],"address":"","pod":"","node":true},"#;

struct Fake {
    folder: PathBuf,
}

impl Fake {
    fn new() -> Self {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let name = format!("vm-gui-test-{}-{}", std::process::id(), NUMBER.fetch_add(1, Ordering::Relaxed));
        let fake = Self { folder: std::env::temp_dir().join(name) };
        fs::create_dir_all(&fake.folder).unwrap();
        fake.put("version", r#"{"version":"0.4.0","updates":true}"#);
        fake.put("qemu", r#"{"path":"C:\\qemu"}"#);
        fake.put("asked", "");
        fake.put("do", "");
        fake.machines(&[]);
        fake.containers(CONTAINERS);
        fake.kube(KUBE);
        fake.put(
            "about",
            "Name:   db-0\nEvents:\n  Warning  FailedScheduling  0/3 nodes are available: 3 Insufficient memory.\n",
        );
        fake.kinds(KINDS);
        fake.put("configmaps", &CONFIGMAPS.replace('\n', ""));
        fake.put("yaml", YAML);
        fake.put("log", "ready");
        fake.put("inspect", INSPECT);
        fake.put("files", FILES);
        fake.put("file", FILE);
        fake.put("builds", BUILDS);
        fake.put("build", "#1 [internal] load build definition from Dockerfile\n#1 DONE 0.0s\n#5 RUN npm ci\n");
        fake.program(PROGRAM);
        fake
    }

    fn program(&self, text: &str) {
        self.put("text", text);
        let mut install = std::process::Command::new("install");
        let made = install.args(["-m", "700", "text", "program"]).current_dir(&self.folder).status().unwrap();
        assert!(made.success());
        fs::rename(self.folder.join("program"), self.folder.join("vm.exe")).unwrap();
    }

    /// Never seen half written.
    fn put(&self, name: &str, text: &str) {
        fs::write(self.folder.join("new"), text).unwrap();
        fs::rename(self.folder.join("new"), self.folder.join(name)).unwrap();
    }

    fn machines(&self, all: &[&str]) {
        let all = format!("[{}]", all.join(",")).replace('\n', "").replace("FOLDER", self.folder.to_str().unwrap());
        self.put("machines", &all);
    }

    fn containers(&self, json: &str) {
        self.put("containers", &json.replace('\n', ""));
    }

    fn kube(&self, json: &str) {
        self.put("kube", &json.replace('\n', ""));
    }

    fn kinds(&self, json: &str) {
        self.put("kinds", &json.replace('\n', ""));
    }

    /// How many of our vm.exe run with these arguments.
    fn follows(&self, args: &str) -> usize {
        let all = std::process::Command::new("ps").args(["axww", "-o", "args"]).output().unwrap();
        let program = format!("{}/vm.exe --json {args}", self.folder.display());
        // A shell that waits for the input to end looks the same.
        String::from_utf8_lossy(&all.stdout).lines().filter(|line| line.ends_with(&program)).count().min(1)
    }

    fn asked(&self) -> Vec<String> {
        fs::read_to_string(self.folder.join("asked")).unwrap().lines().map(String::from).collect()
    }

    fn app(&self, picks: Option<PathBuf>) -> App {
        self.app_that_wakes(picks, Wake::new(|| {}))
    }

    fn app_that_wakes(&self, picks: Option<PathBuf>, wake: Arc<Wake>) -> App {
        let ((to, from), (chosen, picked)) = (mpsc::channel(), mpsc::channel());
        let settings = settings_file(Some(self.folder.join("config").into()), PathBuf::new());
        let host = Host { program: self.folder.join("vm.exe"), settings, to, wake };
        let pick = move |pick: Pick| picks.iter().for_each(|path| chosen.send((pick.clone(), path.clone())).unwrap());
        let mut app = App::new(host, from, Box::new(pick), picked);
        (app.cpus, app.memory, app.editor) = (12, 12 * 1024, Some("Code.exe".into()));
        app.computer.load = Some(23);
        app.computer.memory = Room { free: 2458, all: 12 * 1024 };
        (app.computer.disk, app.computer.drive) = (Room { free: 4301, all: 120 * 1024 }, "C".into());
        app
    }

    /// A window that has heard of the machines and of vm.exe.
    fn open(&self) -> Harness<'static, App> {
        let mut window = self.open_soon(None);
        until(&mut window, |app| app.machines.is_some() && app.about.is_some());
        window
    }

    fn open_soon(&self, picks: Option<PathBuf>) -> Harness<'static, App> {
        Self::show(self.app(picks))
    }

    fn show(app: App) -> Harness<'static, App> {
        let mut has_fonts = false;
        let draw = move |ui: &mut egui::Ui, app: &mut App| {
            if has_fonts {
                return app.ui(ui);
            }
            look::set_up(ui.ctx(), fonts());
            has_fonts = true;
        };
        Harness::builder().with_size(vec2(1080.0, 1400.0)).build_ui_state(draw, app)
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

/// A folder with the fonts of Windows. Without a Windows, those that come with egui have their names.
fn fonts() -> &'static str {
    static FOLDER: OnceLock<&str> = OnceLock::new();
    FOLDER.get_or_init(|| {
        let folder = Path::new("target/fonts");
        fs::create_dir_all(folder).unwrap();
        for (_, file, index) in look::FONTS {
            let to = folder.join(file);
            if !to.exists() && fs::copy(Path::new("/mnt/c/Windows/Fonts").join(file), &to).is_err() && index == 0 {
                fs::write(&to, &egui::FontDefinitions::default().font_data["Ubuntu-Light"].font).unwrap();
            }
        }
        folder.to_str().unwrap()
    })
}

#[track_caller]
fn until(window: &mut Harness<App>, mut right: impl FnMut(&App) -> bool) {
    let begin = Instant::now();
    loop {
        window.step();
        if right(window.state()) {
            break;
        }
        assert!(begin.elapsed() < Duration::from_secs(10), "it did not happen");
        std::thread::sleep(Duration::from_millis(5));
    }
    window.run_steps(2);
}

fn click(window: &mut Harness<App>, name: &str) {
    let mut named = window.get_all_by_label(name).filter(|node| node.accesskit_node().role() != Role::Label);
    let node = named.next().expect(name);
    assert!(named.next().is_none(), "two are called {name}");
    node.click();
    drop(named);
    window.run_steps(3);
}

#[track_caller]
fn idle(window: &mut Harness<App>) {
    until(window, |app| app.jobs.is_empty());
}

/// A short job may have begun and ended before anyone looks at the jobs, so this asks what vm.exe was called for.
#[track_caller]
fn done(window: &mut Harness<App>, fake: &Fake, runs: usize) {
    until(window, |_| fake.asked().iter().filter(|asked| asked.starts_with("run")).count() == runs);
    idle(window);
}

fn write(window: &mut Harness<App>, field: &str, text: &str) {
    click(window, field);
    window.event(egui::Event::Text(text.into()));
    window.run_steps(2);
}

#[test]
fn the_first_machine_is_made_with_a_few_clicks() {
    let fake = Fake::new();
    fake.put("do", "echo '{\"event\":\"downloading\",\"code\":\"debian\",\"percent\":37}' >&2; until [ -e go ]; do sleep 0.02; done");
    let mut window = fake.open();
    assert_eq!(window.state().page, Page::Empty);
    window.get_all_by_label("新增虛擬機").last().unwrap().click();
    window.run_steps(3);
    click(&mut window, "Debian 13");
    write(&mut window, "Linux 的使用者名稱", "me");
    click(&mut window, "建立");
    assert_eq!(window.state().page, Page::Machine("debian".into(), Tab::Overview));
    until(&mut window, |app| app.jobs["debian"].percent == Some(37));
    window.get_by_label("debian, 正在下載 Debian 13 37%");
    window.get_by_label("正在下載 Debian 13…");

    fake.machines(&[&STOPPED.replace("build", "debian")]);
    fake.put("go", "");
    idle(&mut window);
    until(&mut window, |app| app.find("debian").is_some());
    assert_eq!(fake.asked(), ["new debian --os debian --user me --cpu 2 --mem 2048M --disk 20G"]);
    assert_eq!(window.state().page, Page::Machine("debian".into(), Tab::Overview));
    assert!(window.state().failures.is_empty());
}

#[test]
fn qemu_is_downloaded_first_if_there_is_none() {
    let fake = Fake::new();
    fake.put("qemu", r#"{"path":""}"#);
    let mut window = fake.open();
    window.state_mut().page = Page::New;
    window.run_steps(2);
    window.get_by_label_contains("會一起下載執行虛擬機的 QEMU");
    click(&mut window, "建立");
    idle(&mut window);
    assert_eq!(fake.asked(), ["qemu download", "new ubuntu --os ubuntu --user dev --cpu 2 --mem 2048M --disk 20G"]);
}

#[test]
fn what_failed_is_told_and_can_be_tried_again() {
    let fake = Fake::new();
    fake.put(
        "do",
        "[ -e fine ] || { echo '{\"event\":\"error\",\"code\":\"memory\",\"text\":\"no memory\"}' >&2; exit 1; }",
    );
    fake.machines(&[STOPPED]);
    let mut window = fake.open();
    click(&mut window, "開機");
    idle(&mut window);
    window.get_by_label_contains("Windows 剩下的記憶體不夠");
    fake.put("fine", "");
    click(&mut window, "再試一次");
    idle(&mut window);
    assert_eq!(fake.asked(), ["start build", "start build"]);
    assert!(window.query_by_label_contains("記憶體不夠").is_none());
}

#[test]
fn a_machine_whose_script_failed_is_not_made_twice() {
    let fake = Fake::new();
    fake.put("do", "until [ -e go ]; do sleep 0.02; done; echo '{\"event\":\"error\",\"code\":\"init\",\"text\":\"exit code 1\"}' >&2; exit 1");
    let mut window = fake.open();
    window.state_mut().page = Page::New;
    window.run_steps(2);
    click(&mut window, "建立");
    fake.machines(&[&RUNNING.replace("\"dev\"", "\"ubuntu\"").replace("done", "unfinished")]);
    until(&mut window, |app| app.find("ubuntu").is_some());
    fake.put("go", "");
    idle(&mut window);
    window.get_by_label_contains("初始化腳本失敗");
    assert!(window.query_by_label("再試一次").is_none());
    fake.put("do", "");
    click(&mut window, "重跑");
    idle(&mut window);
    assert_eq!(fake.asked().last().unwrap(), "init ubuntu");
}

#[test]
fn a_machine_is_not_opened_before_it_lets_anybody_in() {
    let fake = Fake::new();
    let starting = RUNNING.replace("\"ready\":true", "\"ready\":false").replace(WITH_DOCKER.0, WITH_DOCKER.1);
    fake.machines(&[&starting]);
    let mut window = fake.open();
    let can = |window: &Harness<App>, name| !window.get_by_label(name).accesskit_node().is_disabled();
    assert_eq!((can(&window, "開啟終端機"), can(&window, "開啟"), can(&window, "關機")), (false, false, true));
    window.get_by_label("dev, Ubuntu 24.04 · 正在開機");
    click(&mut window, "容器");
    window.get_by_label("正在開機…");
    assert_eq!(fake.follows("docker dev watch"), 0);
    window.state_mut().page = Page::Machine("dev".into(), Tab::Overview);
    fake.machines(&[RUNNING]);
    until(&mut window, |app| app.find("dev").unwrap().power == Power::On);
    window.run_steps(2);
    assert_eq!((can(&window, "開啟終端機"), can(&window, "開啟")), (true, true));
}

#[test]
fn nothing_is_deleted_or_cut_off_without_a_question() {
    let fake = Fake::new();
    fake.machines(&[STOPPED, RUNNING]);
    let mut window = fake.open();
    window.state_mut().page = Page::Machine("build".into(), Tab::Settings);
    window.run_steps(2);
    click(&mut window, "刪除…");
    window.get_by_label("要刪除 build 嗎？");
    assert_eq!(fake.asked().len(), 0);
    click(&mut window, "取消");
    assert_eq!(window.state().question, None);
    click(&mut window, "刪除…");
    window.key_press(egui::Key::Escape);
    window.run_steps(3);
    assert_eq!((window.state().question.clone(), fake.asked().len()), (None, 0));

    click(&mut window, "刪除…");
    click(&mut window, "刪除");
    fake.machines(&[RUNNING]);
    idle(&mut window);
    until(&mut window, |app| app.find("build").is_none());
    assert_eq!(window.state().page, Page::Machine("dev".into(), Tab::Overview));

    click(&mut window, "更多");
    click(&mut window, "強制關機…");
    click(&mut window, "強制關機");
    idle(&mut window);
    assert_eq!(fake.asked(), ["rm build --yes", "stop dev --force"]);
}

#[test]
fn ports_are_added_and_removed() {
    let fake = Fake::new();
    fake.machines(&[RUNNING]);
    let mut window = fake.open();
    write(&mut window, "要新增的連接埠", "9000:90");
    click(&mut window, "新增");
    idle(&mut window);
    assert_eq!(window.state().port, "");
    write(&mut window, "要新增的連接埠", "7000");
    window.key_press(egui::Key::Enter);
    window.run_steps(3);
    idle(&mut window);
    write(&mut window, "要新增的連接埠", "hello");
    window.key_press(egui::Key::Enter);
    window.run_steps(3);
    click(&mut window, "移除 localhost:8080");
    idle(&mut window);
    assert_eq!(fake.asked(), ["port dev 9000:90", "port dev 7000:7000", "port dev 8080 --remove"]);
    assert!(window.query_by_label("移除 localhost:3000").is_none(), "the user did not add it");
    assert!(
        window.query_by_label("用瀏覽器開啟 localhost:5432").is_none(),
        "Windows does not lead to the machine there"
    );
}

#[test]
fn a_port_that_another_machine_has_gets_another_number() {
    let fake = Fake::new();
    fake.machines(&[RUNNING]);
    let mut window = fake.open();
    window.get_by_label("Windows 的程式 已經在用這個號碼，請換一個。");
    let other = RUNNING.replace("\"dev\"", "\"db\"").replace("in use or reserved on Windows", "");
    fake.machines(&[RUNNING, &other]);
    until(&mut window, |app| app.find("db").is_some());
    window.get_by_label("db 已經在用這個號碼，請換一個。");

    click(&mut window, "改用 15432");
    idle(&mut window);
    assert_eq!(fake.asked(), ["port dev 15432:5432"]);
    let new = r#"{"windows":15432,"machine":5432,"problem":"","added":true},{"windows":5432"#;
    fake.machines(&[&RUNNING.replace(r#"{"windows":5432"#, new), &other]);
    until(&mut window, |app| app.find("dev").unwrap().ports.len() == 4);
    window.get_by_label("db 已經在用這個號碼，這台用 localhost:15432。");
    assert!(window.query_by_label("改用 15432").is_none());
}

#[test]
fn a_new_size_is_only_applied_when_the_user_says_so() {
    let fake = Fake::new();
    fake.machines(&[RUNNING, STOPPED]);
    let mut window = fake.open();
    window.state_mut().page = Page::Machine("dev".into(), Tab::Settings);
    window.run_steps(2);
    let mut size = window.state().find("dev").unwrap().size;
    (size.cpus, size.memory) = (6, 8192);
    window.state_mut().size = Some(("dev".into(), size));
    window.run_steps(2);
    window.get_by_label("下次開機才生效。");
    assert_eq!(fake.asked().len(), 0);
    click(&mut window, "套用");
    fake.machines(&[&RUNNING.replace("\"cpus\":4,\"memoryMB\":4096", "\"cpus\":6,\"memoryMB\":8192")]);
    idle(&mut window);
    until(&mut window, |app| app.size.is_none());
    assert_eq!(fake.asked(), ["set dev --cpu 6 --mem 8192M --disk 40G"]);
}

#[test]
fn a_script_is_chosen_and_run() {
    let fake = Fake::new();
    fake.machines(&[STOPPED]);
    let mut window = fake.open_soon(Some("C:\\a b\\setup.sh".into()));
    until(&mut window, |app| app.machines.is_some() && app.about.is_some());
    window.state_mut().page = Page::Machine("build".into(), Tab::Settings);
    window.run_steps(2);
    click(&mut window, "選擇腳本…");
    idle(&mut window);
    window.state_mut().page = Page::New;
    window.run_steps(2);
    click(&mut window, "選擇腳本…");
    click(&mut window, "建立");
    idle(&mut window);
    let new = "new ubuntu --os ubuntu --user dev --cpu 2 --mem 2048M --disk 20G --init C:\\a b\\setup.sh";
    assert_eq!(fake.asked(), ["init build C:\\a b\\setup.sh", new]);
}

#[test]
fn an_update_asks_to_open_the_window_again() {
    let fake = Fake::new();
    let mut window = fake.open();
    window.state_mut().page = Page::Settings;
    window.run_steps(2);
    click(&mut window, "檢查更新");
    idle(&mut window);
    window.get_by_label("已經是最新版。");
    fake.put("do", "[ \"$1\" != update ] || echo '{\"version\":\"0.5.0\",\"updates\":true}' >version");
    click(&mut window, "檢查更新");
    idle(&mut window);
    until(&mut window, App::is_updated);
    window.get_by_label("版本 0.5.0");
    window.get_by_label("重新打開");
}

#[test]
fn a_vm_exe_that_is_missing_or_old_is_told() {
    let fake = Fake::new();
    fake.put("old", "");
    let mut window = fake.open_soon(None);
    until(&mut window, |app| app.trouble.is_some());
    window.get_by_label_contains("版本和這個視窗不一樣");

    let fake = Fake::new();
    fs::remove_file(fake.folder.join("vm.exe")).unwrap();
    let mut window = fake.open_soon(None);
    until(&mut window, |app| app.trouble.is_some());
    window.get_by_label_contains("它要和 vm-gui.exe 放在同一個資料夾");
}

#[test]
fn watching_ends_with_the_window() {
    let fake = Fake::new();
    let window = fake.open();
    assert_eq!(fake.follows("watch"), 1);
    drop(window);
    // The thread notices it when there is news, and a real window takes its pipes along when it ends.
    fake.machines(&[STOPPED]);
    let begin = Instant::now();
    while fake.follows("watch") > 0 {
        assert!(begin.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_program_only_stays_if_the_user_wants_that() {
    let fake = Fake::new();
    let settings = fake.folder.join("config/vm");
    let mut window = fake.open();
    window.state_mut().page = Page::Settings;
    window.run_steps(2);
    assert!(!window.state().stays);
    click(&mut window, "關掉視窗後留在系統匣");
    assert!(window.state().stays && fake.app(None).stays);
    let files = || fs::read_dir(&settings).unwrap().map(|file| file.unwrap().file_name()).collect::<Vec<_>>();
    assert_eq!(files(), ["window.json"], "settings.json is only for vm.exe");
    click(&mut window, "關掉視窗後留在系統匣");
    assert!(!window.state().stays && !fake.app(None).stays);
    for broken in ["", "{\"tray\":", "[true]", "{\"tray\":\"yes\"}"] {
        fs::write(settings.join("window.json"), broken).unwrap();
        assert!(!fake.app(None).stays, "{broken}");
    }
}

#[test]
fn a_setting_that_cannot_be_kept_is_told_and_does_not_look_kept() {
    let fake = Fake::new();
    fake.put("config", "a file where the folder should be");
    let mut window = fake.open();
    window.state_mut().page = Page::Settings;
    window.run_steps(2);
    click(&mut window, "關掉視窗後留在系統匣");
    assert!(!window.state().stays);
    window.get_by_label_contains("沒辦法儲存設定");
}

/// `folders.go` does the same with it.
#[test]
fn the_settings_are_where_vm_exe_has_its_own() {
    let file = |base: Option<&str>| settings_file(base.map(Into::into), "/home/me".into());
    assert_eq!(file(Some("/else/where")), Path::new("/else/where/vm/window.json"));
    for ignored in [None, Some(""), Some("not/absolute")] {
        assert_eq!(file(ignored), Path::new("/home/me/.config/vm/window.json"), "{ignored:?}");
    }
}

#[test]
fn machines_are_switched_at_the_icon_without_a_window() {
    let fake = Fake::new();
    fake.put("do", "until [ -e go ]; do sleep 0.02; done");
    let mut app = fake.app(None);
    let line = |text: &str, choice| Item { text: text.into(), choice };
    let rest = [line("開啟視窗", Some(Choice::Open)), line("結束", Some(Choice::Quit))];
    assert_eq!(app.menu(), rest, "nothing is known yet");

    fake.machines(&[RUNNING, STOPPED]);
    let hear_until = |app: &mut App, right: fn(&App) -> bool| {
        let begin = Instant::now();
        while !right(app) {
            assert!(begin.elapsed() < Duration::from_secs(10), "it did not happen");
            std::thread::sleep(Duration::from_millis(5));
            app.hear();
        }
    };
    hear_until(&mut app, |app| app.find("build").is_some());
    let stop = Choice::Do("dev".into(), Work::Stop);
    let start = line("build · 已關機\t開機", Some(Choice::Do("build".into(), Work::Start)));
    let menu = [line("dev · 執行中\t關機", Some(stop)), start.clone(), line("", None)];
    assert_eq!(app.menu(), [&menu[..], &rest].concat());

    app.start("dev", Work::Stop);
    app.start("new", Work::New(crate::app::blank()));
    let menu = [line("dev · 正在關機", None), start, line("new · 正在建立", None), line("", None)];
    assert_eq!(app.menu(), [&menu[..], &rest].concat(), "what is busy cannot be chosen");
    fake.put("go", "");
    hear_until(&mut app, |app| app.jobs.is_empty());
    assert!(fake.asked().contains(&"stop dev".into()));
}

#[test]
fn only_what_fails_from_the_icon_calls_for_a_window() {
    let fake = Fake::new();
    fake.put("do", "echo '{\"event\":\"error\",\"code\":\"memory\",\"text\":\"no memory\"}' >&2; exit 1");
    fake.machines(&[STOPPED]);
    let mut app = fake.app(None);
    let fails = |app: &mut App| {
        let begin = Instant::now();
        while !app.jobs.is_empty() || app.failures.is_empty() {
            assert!(begin.elapsed() < Duration::from_secs(10), "it does not fail");
            std::thread::sleep(Duration::from_millis(5));
            app.hear();
        }
        app.failed_from_menu.take()
    };
    app.start_from_menu("build".into(), Work::Start);
    assert_eq!(fails(&mut app).as_deref(), Some("build"));
    app.start("build", Work::Start);
    assert_eq!(fails(&mut app), None, "whoever did this has a window");
}

#[test]
fn without_a_window_only_the_machines_are_watched() {
    let fake = Fake::new();
    let mut window = with_containers(&fake);
    go(&mut window, Page::Container("bbb".into()));
    let docker = ["docker dev watch", "docker dev logs web"];
    let ran = |count: usize| {
        let begin = Instant::now();
        while docker.map(|args| fake.follows(args)) != [count; 2] {
            assert!(begin.elapsed() < Duration::from_secs(10), "{count} of each did not happen");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    ran(1);
    let shown = Rc::new(());
    let its = shown.clone();
    let app = window.state_mut();
    app.pick = Box::new(move |_| drop(its.clone()));

    app.rest();
    ran(0);
    assert_eq!(Rc::strong_count(&shown), 1, "a window that is still used does not close");
    fake.machines(&[&RUNNING.replace(WITH_DOCKER.0, WITH_DOCKER.1)]);
    let begin = Instant::now();
    while app.find("build").is_some() {
        assert!(begin.elapsed() < Duration::from_secs(10), "nobody hears that a machine is gone");
        std::thread::sleep(Duration::from_millis(5));
        app.hear();
    }
    assert_eq!((fake.follows("watch"), fake.follows(docker[0])), (1, 0));

    until(&mut window, docker_is_seen);
    ran(1);
    assert_eq!(window.state().page, Page::Container("bbb".into()));
}

/// egui only passes on the first news until it has drawn, and without a window nothing is drawn.
#[test]
fn news_wakes_the_program_also_without_a_window() {
    let fake = Fake::new();
    let wake = Wake::new(|| {});
    let mut app = fake.app_that_wakes(None, wake.clone());
    for (name, machine) in [("dev", RUNNING), ("build", STOPPED), ("dev", RUNNING)] {
        fake.machines(&[machine]);
        let begin = Instant::now();
        while app.find(name).is_none() {
            assert!(begin.elapsed() < Duration::from_secs(10), "it sleeps through the news");
            std::thread::sleep(Duration::from_millis(5));
            if wake.is_due() {
                app.hear();
            }
        }
    }
}

/// Windows drops messages when there are more than 10,000 in the queue.
#[test]
fn a_flood_of_news_wakes_the_program_once() {
    let told = Arc::new(AtomicU32::new(0));
    let count = told.clone();
    let wake = Wake::new(move || {
        count.fetch_add(1, Ordering::Relaxed);
    });
    wake.after(Duration::MAX);
    assert!(!wake.is_due() && wake.next().is_some());
    for _ in 0..20_000 {
        wake.after(Duration::ZERO);
    }
    assert_eq!(told.load(Ordering::Relaxed), 2, "later, and then at once");
    assert!(wake.is_due() && !wake.is_due() && wake.next().is_none());
}

const WITH_DOCKER: (&str, &str) =
    ("\"docker\":false,\"dockerInstalled\":false", "\"docker\":true,\"dockerInstalled\":true,\"names\":true");

fn docker_is_seen(app: &App) -> bool {
    app.docker().is_some()
}

/// A window that shows the containers of the machine "dev", which is on and has Docker.
fn with_containers(fake: &Fake) -> Harness<'static, App> {
    fake.machines(&[&RUNNING.replace(WITH_DOCKER.0, WITH_DOCKER.1), STOPPED]);
    let mut window = fake.open();
    click(&mut window, "容器");
    until(&mut window, docker_is_seen);
    window
}

/// The same, and every dialog for a file ends with this one.
fn with_containers_and_a_file(fake: &Fake, path: &Path) -> Harness<'static, App> {
    fake.machines(&[&RUNNING.replace(WITH_DOCKER.0, WITH_DOCKER.1)]);
    let mut window = fake.open_soon(Some(path.into()));
    until(&mut window, docker_is_seen);
    window
}

fn go(window: &mut Harness<App>, page: Page) {
    window.state_mut().page = page;
    window.run_steps(3);
}

/// The names in the table of containers, from top to bottom.
fn table(window: &Harness<App>) -> Vec<String> {
    let names = ["db", "web", "shop", "shop-api-1", "shop-db-1", "shop-job-1"];
    let high = |name: &&str| {
        let mut all = window.query_all_by_label(name);
        let line = all.rfind(|node| node.accesskit_node().role() == Role::Button)?;
        Some((line.rect().top() as i32, name.to_string()))
    };
    let mut lines: Vec<_> = names.iter().filter_map(high).collect();
    lines.sort();
    lines.into_iter().map(|(_, name)| name).collect()
}

#[test]
fn docker_is_switched_on_with_one_click() {
    let fake = Fake::new();
    fake.put("do", "echo '{\"event\":\"downloading\",\"code\":\"docker\",\"percent\":37}' >&2; until [ -e go ]; do sleep 0.02; done");
    fake.machines(&[RUNNING]);
    let mut window = fake.open();
    assert!(window.query_by_label("映像檔").is_none(), "there are no images without Docker");
    click(&mut window, "容器");
    window.get_by_label("在 dev 啟用 Docker");
    assert_eq!(fake.follows("docker dev watch"), 0, "there is nothing to ask Docker");
    click(&mut window, "啟用 Docker");
    until(&mut window, |app| app.jobs["dev"].percent == Some(37));
    window.get_by_label("正在下載 Docker…");
    assert!(window.query_by_label("啟用 Docker").is_none());

    fake.containers(NO_CONTAINERS);
    fake.machines(&[&RUNNING.replace(WITH_DOCKER.0, WITH_DOCKER.1)]);
    fake.put("go", "");
    idle(&mut window);
    until(&mut window, docker_is_seen);
    window.get_by_label("還沒有容器");
    window.get_by_label("映像檔");
    assert_eq!(fake.asked(), ["docker dev on"]);
}

#[test]
fn the_log_shows_why_docker_could_not_be_installed() {
    let fake = Fake::new();
    fake.put("do", "echo '{\"event\":\"error\",\"code\":\"docker\",\"text\":\"exit code 100\"}' >&2; exit 1");
    fake.put("docker.log", "E: no route to download.docker.com\n");
    fake.machines(&[RUNNING]);
    let mut window = fake.open();
    click(&mut window, "容器");
    click(&mut window, "啟用 Docker");
    idle(&mut window);
    window.get_by_label("Docker 沒有設定好。看過記錄後可以再試一次。");
    window.get_by_label("再試一次");
    click(&mut window, "看記錄");
    window.get_by_label("E: no route to download.docker.com");
}

#[test]
fn containers_are_started_stopped_and_deleted() {
    let fake = Fake::new();
    let mut window = with_containers(&fake);
    window.get_by_label("3 個執行中，共 5 個");
    click(&mut window, "啟動 db");
    click(&mut window, "停止 web");
    idle(&mut window);
    let mut asked = fake.asked();
    asked.sort();
    assert_eq!(asked, ["run dev docker start aaa", "run dev docker stop bbb"]);

    click(&mut window, "刪除 web…");
    window.get_by_label_contains("它還在執行");
    click(&mut window, "取消");
    assert_eq!(fake.asked().len(), 2);
    click(&mut window, "刪除 web…");
    click(&mut window, "刪除");
    idle(&mut window);
    click(&mut window, "清理…");
    window.get_by_label("會刪除 db、shop-job-1。沒有放在 Volume 或資料夾裡的檔案會一起刪掉。");
    click(&mut window, "刪除");
    idle(&mut window);
    assert_eq!(fake.asked()[2..], ["run dev docker rm --force bbb", "run dev docker container rm aaa eee"]);
}

/// The one who answers saw a list, and only what was in it may be gone.
#[test]
fn only_what_the_question_was_about_is_deleted() {
    let fake = Fake::new();
    let mut window = with_containers(&fake);
    click(&mut window, "清理…");
    fake.containers(&CONTAINERS.replacen("\"state\":\"running\"", "\"state\":\"exited\"", 1));
    until(&mut window, |app| {
        app.docker().is_some_and(|its| its.containers.iter().filter(|its| !its.runs()).count() == 3)
    });
    click(&mut window, "刪除");
    idle(&mut window);
    assert_eq!(fake.asked(), ["run dev docker container rm aaa eee"], "web stopped after that");
}

#[test]
fn a_project_is_deleted_as_a_whole_also_when_only_a_part_is_shown() {
    let fake = Fake::new();
    let mut window = with_containers(&fake);
    click(&mut window, "已停止");
    assert_eq!(table(&window), ["shop", "shop-job-1", "db"]);
    window.get_by_label("停止 shop");
    click(&mut window, "刪除 shop…");
    window.get_by_label("會停止並刪除它的 3 個容器和網路。Volume 會留著。");
}

#[test]
fn what_docker_refuses_is_told_with_the_name_of_the_container() {
    let fake = Fake::new();
    fake.put(
        "do",
        "printf 'Error response from daemon: container is marked for removal\\n\\nRun docker --help\\n' >&2; exit 1",
    );
    let mut window = with_containers(&fake);
    click(&mut window, "啟動 db");
    idle(&mut window);
    window.get_by_label("db：container is marked for removal");
    fake.put("do", "");
    click(&mut window, "再試一次");
    idle(&mut window);
    assert_eq!(fake.asked(), ["run dev docker start aaa"; 2]);
    assert!(window.query_by_label_contains("marked for removal").is_none());
}

#[test]
fn a_container_that_is_busy_does_not_keep_the_others_waiting() {
    let fake = Fake::new();
    fake.put("do", "until [ -e go ]; do sleep 0.02; done");
    let mut window = with_containers(&fake);
    click(&mut window, "停止 web");
    click(&mut window, "停止 web");
    click(&mut window, "停止 shop");
    click(&mut window, "停止 shop-api-1");
    click(&mut window, "啟動 db");
    assert_eq!(window.state().jobs.len(), 3, "the project is stopping, and its containers with it");
    fake.put("go", "");
    idle(&mut window);
    assert_eq!(fake.asked().len(), 4, "two for the project; a second click on a busy one does nothing");
}

#[test]
fn a_project_is_one_line_that_can_be_opened_and_controlled() {
    let fake = Fake::new();
    let mut window = with_containers(&fake);
    assert_eq!(table(&window), ["shop", "shop-api-1", "shop-db-1", "shop-job-1", "db", "web"]);
    click(&mut window, "shop");
    assert_eq!(table(&window), ["shop", "db", "web"]);
    write(&mut window, "搜尋", "API");
    assert_eq!(table(&window), ["shop", "shop-api-1", "shop-job-1"], "what is searched is shown even if it is closed");
    window.state_mut().search.clear();
    window.run_steps(2);
    click(&mut window, "shop");

    click(&mut window, "停止 shop");
    idle(&mut window);
    click(&mut window, "刪除 shop…");
    window.get_by_label("會停止並刪除它的 3 個容器和網路。Volume 會留著。");
    click(&mut window, "刪除");
    idle(&mut window);
    // Compose leaves out what `docker compose run` started.
    let stop = ["run dev docker compose --progress quiet --project-name shop stop", "run dev docker stop ccc ddd"];
    let down = "run dev docker compose --progress quiet --project-name shop down --remove-orphans";
    assert_eq!(fake.asked(), [&stop[..], &stop[..], &[down]].concat());

    click(&mut window, "看 shop 的記錄");
    until(&mut window, |_| fake.follows("docker dev logs shop-api-1 shop-db-1 shop-job-1") == 1);
}

#[test]
fn the_busiest_containers_can_be_put_first() {
    let fake = Fake::new();
    let mut window = with_containers(&fake);
    click(&mut window, "用CPU排序");
    assert_eq!(table(&window), ["shop", "shop-api-1", "shop-db-1", "shop-job-1", "web", "db"]);
    click(&mut window, "用CPU排序");
    assert_eq!(table(&window), ["shop", "shop-job-1", "shop-db-1", "shop-api-1", "db", "web"]);
    click(&mut window, "執行中");
    assert_eq!(table(&window), ["shop", "shop-db-1", "shop-api-1", "web"]);
    click(&mut window, "已停止");
    assert_eq!(table(&window), ["shop", "shop-job-1", "db"]);
}

#[test]
fn a_log_is_only_asked_for_while_it_is_shown() {
    let fake = Fake::new();
    let mut window = with_containers(&fake);
    click(&mut window, "web");
    let lines = |app: &App| app.container_logs.as_ref().map_or(0, |(_, feed)| feed.seen.lock().unwrap().lines.len());
    until(&mut window, |app| lines(app) == 1);
    window.get_by_label("ready");
    assert_eq!((fake.follows("docker dev watch"), fake.follows("docker dev logs web")), (1, 1));
    fake.put("log", "GET /");
    until(&mut window, |app| lines(app) == 2);
    write(&mut window, "在記錄裡找", "get");
    window.get_by_label("GET /");
    assert!(window.query_by_label("ready").is_none());

    click(&mut window, "回到容器");
    assert_eq!(window.state().page, Page::Docker(Shelf::Containers));
    until(&mut window, |_| fake.follows("docker dev logs web") == 0);
}

#[test]
fn a_log_that_cannot_be_read_is_told_and_not_asked_for_again() {
    let fake = Fake::new();
    let refuse = r#"echo "$*" >>asked; echo '{"event":"error","text":"configured logging driver does not support reading"}' >&2; exit 1 ;;"#;
    fake.program(&PROGRAM.replace("follow log ;;", refuse));
    let mut window = with_containers(&fake);
    click(&mut window, "web");
    until(&mut window, |app| app.container_logs.as_ref().is_some_and(|(_, feed)| feed.ended()));
    window.get_by_label("這個容器的記錄不是由 Docker 保存，在這裡看不到。");
    window.state_mut().container_logs.as_mut().unwrap().1.since -= Duration::from_secs(60);
    window.run_steps(2);
    assert_eq!(fake.asked(), ["docker dev logs web"]);
    fake.program(PROGRAM);
    click(&mut window, "再試一次");
    until(&mut window, |_| fake.follows("docker dev logs web") == 1);
    assert!(window.query_by_label_contains("在這裡看不到").is_none());
}

#[test]
fn the_page_of_a_container_says_how_it_was_made() {
    let fake = Fake::new();
    let mut window = with_containers(&fake);
    click(&mut window, "web");
    click(&mut window, "資訊");
    until(&mut window, |app| app.inspected.as_ref().is_some_and(|(_, feed)| feed.ended()));
    for text in [
        "/docker-entrypoint.sh nginx -g daemon off;",
        "隨 Docker 啟動，除非自己停止它",
        "沒有對外",
        "虛擬機的 5432，Windows 連不到",
        "C:\\Users\\me\\site，唯讀",
        "Volume cache",
        "172.17.0.2",
        "TZ=Asia/Taipei",
    ] {
        window.get_by_label(text);
    }
    assert_eq!(window.get_all_by_label("localhost:8080").count(), 2, "for the browser and to read");
    fake.put("inspect", &INSPECT.replace("172.17.0.2", "172.17.0.9"));
    click(&mut window, "停止");
    idle(&mut window);
    until(&mut window, |app| app.inspected.as_ref().is_some_and(|(_, feed)| feed.ended()));
    window.get_by_label("172.17.0.9");
    fake.containers(NO_CONTAINERS);
    until(&mut window, |app| app.page == Page::Docker(Shelf::Containers));
}

#[test]
fn a_new_container_is_run_as_the_user_describes_it() {
    let fake = Fake::new();
    let mut window = with_containers(&fake);
    click(&mut window, "新增容器");
    click(&mut window, "執行");
    assert_eq!(window.state().page, Page::Run, "there is no image yet");
    write(&mut window, "要執行的映像檔", "nginx:alpine");
    write(&mut window, "連接埠", "8081");
    write(&mut window, "掛載", "C:\\my site:/data:ro\nfiles:/files");
    write(&mut window, "環境變數", "A=it's b\n\nC=");
    write(&mut window, "指令", "sleep 5");
    click(&mut window, "隨 Docker 啟動");
    click(&mut window, "執行");
    assert_eq!(window.state().page, Page::Docker(Shelf::Containers));
    idle(&mut window);
    let run = |create: &str| {
        format!(
            "run dev sh -c id=$(docker create {create}) && {{ docker start $id || {{ docker rm --volumes $id; exit 1; }}; }}"
        )
    };
    let create = "--restart unless-stopped -p 8081:8081 -e 'A=it'\\''s b' -e 'C=' \
        -v '/mnt/c/my site:/data:ro' -v 'files:/files' 'nginx:alpine' sleep 5";
    assert_eq!(fake.asked(), [run(create)]);

    click(&mut window, "新增容器");
    write(&mut window, "要執行的映像檔", "redis");
    write(&mut window, "名稱", "cache");
    click(&mut window, "執行");
    idle(&mut window);
    assert_eq!(fake.asked()[1..], ["docker dev pull redis", &run("--name cache 'redis'")]);
}

/// Otherwise it is the shell of the machine that sees them.
#[test]
fn what_only_a_shell_understands_is_for_the_one_of_the_container() {
    for (typed, right) in [
        ("sleep 5", "sleep 5"),
        ("redis-server --requirepass 'a b' --dir=\"/x y\"", "redis-server --requirepass 'a b' --dir=\"/x y\""),
        ("sh -c 'echo $HOME && ls *'", "sh -c 'echo $HOME && ls *'"),
        (r"echo a\;b", r"echo a\;b"),
        ("npm install && npm start", "sh -c 'npm install && npm start'"),
        ("echo $HOME", "sh -c 'echo $HOME'"),
        ("sh -c \"echo $HOME\"", "sh -c 'sh -c \"echo $HOME\"'"),
        ("ls *", "sh -c 'ls *'"),
        ("echo it's", "sh -c 'echo it'\\''s'"),
        (r"echo \", r"sh -c 'echo \'"),
    ] {
        let its = ToRun { image: "box".into(), command: typed.into(), ..ToRun::default() };
        let begin = format!("id=$(docker create 'box' {right}) && ");
        assert!(its.command().starts_with(&begin), "{typed}: {}", its.command());
    }
}

#[test]
fn the_text_of_an_env_file_is_understood() {
    for (line, right) in [
        ("TZ=Asia/Taipei", Some("TZ=Asia/Taipei")),
        ("export KEY = \"a b\"", Some("KEY=a b")),
        ("NAME='it is # 1' # the first", Some("NAME=it is # 1")),
        ("COLOR=#fff # white", Some("COLOR=#fff")),
        ("A=it's b", Some("A=it's b")),
        ("QUOTED=\"a\"b", Some("QUOTED=\"a\"b")),
        ("EMPTY=", Some("EMPTY=")),
        ("URL=http://x/?a=1&b=2", Some("URL=http://x/?a=1&b=2")),
        ("=x", None),
        ("NAME", None),
        ("two words=x", None),
    ] {
        assert_eq!(read_variable(line).as_deref(), right, "{line}");
    }
    let fake = Fake::new();
    let mut window = with_containers(&fake);
    click(&mut window, "新增容器");
    write(&mut window, "要執行的映像檔", "nginx:alpine");
    write(&mut window, "環境變數", "# database\n\n  # DB=old\nexport DB=\"new one\"\n");
    click(&mut window, "執行");
    idle(&mut window);
    assert!(fake.asked()[0].contains("docker create -e 'DB=new one' 'nginx:alpine'"), "{:?}", fake.asked());
}

#[test]
fn a_new_container_that_fails_can_be_changed() {
    let fake = Fake::new();
    fake.put("do", "echo 'Error response from daemon: failed to set up container networking: Bind for 0.0.0.0:8080 failed: port is already allocated' >&2; exit 1");
    let mut window = with_containers(&fake);
    click(&mut window, "新增容器");
    write(&mut window, "要執行的映像檔", "nginx:alpine");
    write(&mut window, "連接埠", "8080:80");
    click(&mut window, "執行");
    idle(&mut window);
    window.get_by_label("nginx:alpine：虛擬機裡已經有程式在用 8080，請換一個連接埠。");
    click(&mut window, "修改");
    assert_eq!((window.state().page.clone(), window.state().to_run.ports.as_str()), (Page::Run, "8080:80"));
    assert!(window.state().failures.is_empty());
}

#[test]
fn a_container_that_cannot_be_described_is_not_run() {
    let fake = Fake::new();
    let mut window = with_containers(&fake);
    click(&mut window, "新增容器");
    write(&mut window, "要執行的映像檔", "nginx");
    for (field, wrong, why) in [
        ("名稱", "-a", "開頭要是英文或數字"),
        ("連接埠", "80:x", "寫成 8080:80"),
        ("掛載", "D:\\x:/data", "只能用 C 槽的"),
        ("環境變數", "=x", "名稱=內容"),
    ] {
        write(&mut window, field, wrong);
        window.get_by_label_contains(why);
        click(&mut window, "執行");
        assert_eq!(window.state().page, Page::Run, "{field}");
        window.state_mut().to_run = ToRun { image: "nginx".into(), ..ToRun::default() };
        window.run_steps(2);
    }
    click(&mut window, "執行");
    idle(&mut window);
    assert_eq!(fake.asked().len(), 2);
}

#[test]
fn only_images_that_no_container_uses_are_deleted() {
    let fake = Fake::new();
    let mut window = with_containers(&fake);
    click(&mut window, "映像檔");
    window.get_by_label("共 6 個");
    click(&mut window, "刪除 nginx:alpine…");
    assert_eq!(window.state().question, None);
    click(&mut window, "刪除 busybox:latest…");
    click(&mut window, "刪除");
    idle(&mut window);
    click(&mut window, "刪除 沒有名稱（i5）…");
    click(&mut window, "刪除");
    idle(&mut window);
    click(&mut window, "刪除 ghcr.io/shop/api（i6）…");
    click(&mut window, "刪除");
    idle(&mut window);
    let remove = "run dev docker image rm";
    let asked = ["busybox:latest busybox:1.37", "sha256:i5", "sha256:i6"].map(|images| format!("{remove} {images}"));
    assert_eq!(fake.asked(), asked, "a name without a tag would be that of the latest one");

    write(&mut window, "要下載的映像檔", "redis:8");
    window.key_press(egui::Key::Enter);
    window.run_steps(3);
    idle(&mut window);
    assert_eq!(fake.asked().last().unwrap(), "docker dev pull redis:8");
    click(&mut window, "用 nginx:alpine 新增容器");
    assert_eq!((window.state().page.clone(), window.state().to_run.image.as_str()), (Page::Run, "nginx:alpine"));

    click(&mut window, "映像檔");
    click(&mut window, "用 沒有名稱（i5） 新增容器");
    click(&mut window, "執行");
    idle(&mut window);
    assert!(fake.asked().last().unwrap().contains("docker create 'i5'"));
    assert!(!fake.asked().contains(&"docker dev pull i5".into()), "it is here and has no name to download");
    click(&mut window, "映像檔");
    click(&mut window, "清理…");
    click(&mut window, "刪除");
    idle(&mut window);
    let clean = ["image rm busybox:latest busybox:1.37 sha256:i5 sha256:i6", "builder prune --force"];
    assert!(fake.asked().ends_with(&clean.map(|command| format!("run dev docker {command}"))), "{:?}", fake.asked());
}

#[test]
fn volumes_and_networks_that_are_used_stay() {
    let fake = Fake::new();
    let mut window = with_containers(&fake);
    click(&mut window, "Volume");
    until(&mut window, |app| app.sizes.as_ref().is_some_and(|(_, feed)| feed.ended()));
    click(&mut window, "刪除 shop_data…");
    assert_eq!(window.state().question, None);
    click(&mut window, "刪除 old…");
    window.get_by_label("裡面的檔案會一起刪掉，救不回來。");
    click(&mut window, "刪除");
    idle(&mut window);
    click(&mut window, "網路");
    assert!(window.query_by_label("刪除 bridge…").is_none(), "Docker needs its own");
    click(&mut window, "清理…");
    window.get_by_label("會刪除沒有容器在用的 1 個網路。Docker 內建的會留著。");
    click(&mut window, "刪除");
    idle(&mut window);
    assert_eq!(fake.asked(), ["run dev docker volume rm old", "run dev docker network rm left"]);
}

#[test]
fn several_containers_are_chosen_and_stopped_at_once() {
    let fake = Fake::new();
    let mut window = with_containers(&fake);
    click(&mut window, "選取");
    window.get_by_label("選了 0 個");
    click(&mut window, "選取 web");
    click(&mut window, "選取 db");
    click(&mut window, "選取 shop-api-1");
    window.get_by_label("選了 3 個");
    assert_eq!(window.state().page, Page::Docker(Shelf::Containers), "a click chooses, and opens nothing");
    click(&mut window, "選取 db");
    click(&mut window, "停止");
    idle(&mut window);
    assert_eq!(fake.asked(), ["run dev docker stop bbb ccc"]);
    assert_eq!(window.state().chosen, None);

    click(&mut window, "選取");
    click(&mut window, "選取 shop");
    window.get_by_label("選了 3 個");
    click(&mut window, "選取 shop");
    window.get_by_label("選了 0 個");
    click(&mut window, "全選");
    window.get_by_label("選了 5 個");
    window.key_press(egui::Key::Escape);
    window.run_steps(3);
    assert_eq!(window.state().chosen, None);
}

#[test]
fn what_was_confirmed_is_done_also_while_the_same_is_done_to_others() {
    let fake = Fake::new();
    fake.put("do", "until [ -e go ]; do sleep 0.02; done");
    let mut window = with_containers(&fake);
    click(&mut window, "選取");
    click(&mut window, "選取 web");
    click(&mut window, "停止");
    click(&mut window, "清理…");
    click(&mut window, "刪除");
    fake.put("go", "");
    idle(&mut window);
    let mut asked = fake.asked();
    asked.sort();
    assert_eq!(asked, ["run dev docker container rm aaa eee", "run dev docker stop bbb"]);
}

#[test]
fn all_that_is_chosen_is_deleted_after_one_question() {
    let fake = Fake::new();
    let mut window = with_containers(&fake);
    click(&mut window, "選取");
    click(&mut window, "選取 web");
    click(&mut window, "選取 db");
    click(&mut window, "刪除…");
    window.get_by_label("會刪除 db、web。1 個還在執行，會直接停掉。沒有放在 Volume 或資料夾裡的檔案會一起刪掉。");
    window.key_press(egui::Key::Escape);
    window.run_steps(3);
    assert_eq!(window.state().question, None);
    window.get_by_label("選了 2 個");
    click(&mut window, "刪除…");
    click(&mut window, "刪除");
    idle(&mut window);
    assert_eq!(fake.asked(), ["run dev docker container rm --force aaa bbb"]);
}

/// A search hides some lines, and what is not seen must not be deleted.
#[test]
fn only_what_is_shown_can_be_chosen() {
    let fake = Fake::new();
    let mut window = with_containers(&fake);
    click(&mut window, "選取");
    click(&mut window, "全選");
    write(&mut window, "搜尋", "nginx");
    window.get_by_label("選了 1 個");
    click(&mut window, "映像檔");
    assert_eq!(window.state().chosen, None, "it was for the other page");
    click(&mut window, "選取");
    click(&mut window, "選取 nginx:alpine");
    window.get_by_label("選了 1 個");
    click(&mut window, "刪除…");
    assert_eq!(window.state().question, None, "a container uses it");
    click(&mut window, "Volume");
    click(&mut window, "選取");
    click(&mut window, "全選");
    window.get_by_label("選了 1 個");
    click(&mut window, "刪除…");
    window.get_by_label("會刪除 old 和裡面的檔案，救不回來。");
    click(&mut window, "刪除");
    idle(&mut window);
    assert_eq!(fake.asked(), ["run dev docker volume rm old"]);
}

#[test]
fn a_container_without_ports_is_reached_by_its_name() {
    let fake = Fake::new();
    fake.containers(&CONTAINERS.replace("\"ports\":[3000]", "\"ports\":[]"));
    let mut window = with_containers(&fake);
    window.get_by_label("用瀏覽器開啟 localhost:8080");
    window.get_by_label("用瀏覽器開啟 api.shop.localhost");
    fake.machines(&[&RUNNING.replace(WITH_DOCKER.0, "\"docker\":true,\"dockerInstalled\":true")]);
    until(&mut window, |app| app.machines.iter().flatten().all(|its| !its.names));
    assert!(window.query_by_label("用瀏覽器開啟 api.shop.localhost").is_none(), "another machine has port 80");
    click(&mut window, "shop-api-1");
    click(&mut window, "資訊");
    until(&mut window, |app| app.inspected.as_ref().is_some_and(|(_, feed)| feed.ended()));
    window.get_by_label_contains("http://api.shop.localhost（打不開");
}

#[test]
fn the_files_of_a_container_are_looked_through() {
    let fake = Fake::new();
    let mut window = with_containers(&fake);
    click(&mut window, "web");
    click(&mut window, "檔案");
    let seen = |app: &App| app.inside.as_ref().is_some_and(|its| its.feed.ended());
    until(&mut window, seen);
    click(&mut window, "etc");
    until(&mut window, seen);
    click(&mut window, "entry point.sh");
    until(&mut window, seen);
    window.get_by_label("worker_processes auto;");
    window.get_by_label("檔案太大，只顯示最前面的 1 MB。");
    click(&mut window, "etc");
    until(&mut window, seen);
    click(&mut window, "/");
    until(&mut window, seen);
    let asked = ["/", "/etc", "/etc/entry point.sh", "/etc", "/"].map(|path| format!("docker dev files bbb {path}"));
    assert_eq!(fake.asked(), asked);

    window.state_mut().path = "/etc".into();
    click(&mut window, "回到容器");
    click(&mut window, "db");
    click(&mut window, "檔案");
    window.get_by_label("啟動後才看得到裡面的檔案。");
    assert_eq!(window.state().path, "/", "every container has folders of its own");
}

#[test]
fn a_file_is_read_from_its_beginning() {
    let fake = Fake::new();
    let text: String = (1..=200).map(|number| format!("line {number}\\n")).collect();
    fake.put("file", &FILE.replace("user nginx;\\nworker_processes auto;\\n", &text));
    let mut window = with_containers(&fake);
    click(&mut window, "web");
    click(&mut window, "檔案");
    let seen = |app: &App| app.inside.as_ref().is_some_and(|its| its.feed.ended());
    until(&mut window, seen);
    click(&mut window, "entry point.sh");
    until(&mut window, seen);
    window.run_steps(5);
    window.get_by_label("line 1");
    assert!(window.query_by_label("line 200").is_none());
}

#[test]
fn what_is_saved_is_called_as_it_is_and_has_what_a_link_leads_to() {
    let fake = Fake::new();
    fake.put("files", &FILES.replace("it's.conf", ".env"));
    let mut window = with_containers(&fake);
    let picks = Rc::new(RefCell::new(Vec::new()));
    let seen = picks.clone();
    window.state_mut().pick = Box::new(move |pick| seen.borrow_mut().push(pick));
    click(&mut window, "web");
    click(&mut window, "檔案");
    until(&mut window, |app| app.inside.as_ref().is_some_and(|its| its.feed.ended()));
    click(&mut window, "把 .env 存到電腦…");
    click(&mut window, "把 lib 存到電腦…");
    let all: Vec<_> = picks
        .borrow()
        .iter()
        .map(|pick| match pick {
            Pick::Save { name, args, .. } => (name.clone(), args.last().unwrap().clone()),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(all[0].0, ".env");
    assert_eq!(all[1], ("lib.tar".into(), "docker cp --follow-link 'bbb:/lib' -".into()));
}

/// The second was the same job as the first, and nothing said that it was not done.
#[test]
fn two_files_go_into_a_container_at_the_same_time() {
    let fake = Fake::new();
    let mine = fake.folder.join("a.txt");
    fs::write(&mine, "x").unwrap();
    let mut window = with_containers_and_a_file(&fake, &mine);
    window.state_mut().view = View::Files;
    go(&mut window, Page::Container("bbb".into()));
    until(&mut window, |app| app.inside.as_ref().is_some_and(|its| its.feed.ended()));
    fake.put("do", "until [ -e go ]; do sleep 0.02; done");
    click(&mut window, "放進檔案…");
    until(&mut window, |app| app.jobs.len() == 1);
    click(&mut window, "放進檔案…");
    until(&mut window, |app| app.jobs.len() == 2);
    fake.put("go", "");
    idle(&mut window);
    assert_eq!(fake.asked().iter().filter(|asked| asked.starts_with("run")).count(), 2);
}

/// Only this program gives the file its name when it is complete.
#[test]
fn a_program_that_ends_knows_that_a_file_is_not_complete() {
    let fake = Fake::new();
    let mine = fake.folder.join("nginx.tar");
    fake.put("do", "until [ -e go ]; do sleep 0.02; done; printf all");
    let mut window = with_containers_and_a_file(&fake, &mine);
    assert!(!window.state().is_saving());
    go(&mut window, Page::Docker(Shelf::Images));
    click(&mut window, "更多 nginx:alpine");
    click(&mut window, "匯出…");
    until(&mut window, App::is_saving);
    fake.put("go", "");
    until(&mut window, |app| !app.is_saving());
    assert_eq!(fs::read(&mine).unwrap(), b"all");
}

#[test]
fn a_folder_that_is_gone_is_told() {
    let fake = Fake::new();
    let mut window = with_containers(&fake);
    fake.put("files", "");
    click(&mut window, "web");
    click(&mut window, "檔案");
    until(&mut window, |app| app.inside.as_ref().is_some_and(|its| its.feed.ended()));
    window.get_by_label("讀不到這裡。");
    click(&mut window, "/");
}

#[test]
fn files_go_into_a_container_and_out_of_it() {
    let fake = Fake::new();
    let mine = fake.folder.join("it's mine.txt");
    fs::write(&mine, "some\0thing").unwrap();
    let mut window = with_containers_and_a_file(&fake, &mine);
    window.state_mut().view = View::Files;
    go(&mut window, Page::Container("bbb".into()));
    until(&mut window, |app| app.inside.as_ref().is_some_and(|its| its.feed.ended()));

    fake.put("do", "cat >got");
    click(&mut window, "放進檔案…");
    done(&mut window, &fake, 1);
    assert_eq!(fs::read(fake.folder.join("got")).unwrap(), b"some\0thing");
    let asked = fake.asked().into_iter().rfind(|asked| asked.starts_with("run")).unwrap();
    assert!(asked.contains(r#"cat >"$t"/'it'\''s mine.txt' && docker cp "$t"/'it'\''s mine.txt' 'bbb:/'"#), "{asked}");

    fake.put("do", "printf 'from\\0inside'");
    until(&mut window, |app| app.inside.as_ref().is_some_and(|its| its.feed.ended()));
    click(&mut window, "把 entry point.sh 存到電腦…");
    done(&mut window, &fake, 2);
    assert_eq!(fs::read(&mine).unwrap(), b"from\0inside");
    let asked = fake.asked().into_iter().rfind(|asked| asked.starts_with("run")).unwrap();
    assert_eq!(asked, "run dev sh -c docker cp --follow-link 'bbb:/entry point.sh' - | tar -xOf -");
}

/// What was there before is worth more than a half of what was to replace it.
#[test]
fn a_file_that_could_not_be_saved_leaves_the_old_one() {
    let fake = Fake::new();
    let mine = fake.folder.join("nginx.tar");
    fs::write(&mine, "old").unwrap();
    fake.put("do", "printf half; echo 'Error response from daemon: no space left on device' >&2; exit 1");
    let mut window = with_containers_and_a_file(&fake, &mine);
    go(&mut window, Page::Docker(Shelf::Images));
    click(&mut window, "更多 nginx:alpine");
    click(&mut window, "匯出…");
    until(&mut window, |app| !app.failures.is_empty());
    window.get_by_label("nginx:alpine：no space left on device");
    assert_eq!(fs::read(&mine).unwrap(), b"old");
    assert!(!fake.folder.join("nginx.tar.part").exists());
    assert_eq!(fake.asked(), ["run dev docker save nginx:alpine"]);
}

#[test]
fn images_go_to_a_file_and_come_back() {
    let fake = Fake::new();
    let mine = fake.folder.join("all.tar");
    fake.put("do", "[ \"$4\" = load ] && cat >got || printf images");
    let mut window = with_containers_and_a_file(&fake, &mine);
    go(&mut window, Page::Docker(Shelf::Images));
    click(&mut window, "選取");
    click(&mut window, "選取 nginx:alpine");
    click(&mut window, "選取 busybox:latest");
    click(&mut window, "匯出…");
    done(&mut window, &fake, 1);
    assert_eq!(fs::read(&mine).unwrap(), b"images");
    click(&mut window, "匯入…");
    done(&mut window, &fake, 2);
    assert_eq!(fs::read(fake.folder.join("got")).unwrap(), b"images");
    let save = "run dev docker save nginx:alpine busybox:latest busybox:1.37";
    assert_eq!(fake.asked(), [save, "run dev docker load"]);
}

#[test]
fn how_an_image_was_made_can_be_read_later() {
    let fake = Fake::new();
    let mut window = with_containers(&fake);
    click(&mut window, "建置");
    let listed = |app: &App| app.builds.as_ref().is_some_and(|(_, feed)| feed.ended());
    until(&mut window, listed);
    window.get_by_label("共 2 個");
    click(&mut window, "shop/web");
    until(&mut window, |app| app.build_log.as_ref().is_some_and(|(_, feed)| feed.ended()));
    window.get_by_label("#5 RUN npm ci");
    click(&mut window, "回到建置");
    until(&mut window, listed);
    fake.put("builds", BUILDS.lines().next().unwrap());
    click(&mut window, "刪除 shop/web 的記錄");
    idle(&mut window);
    until(&mut window, listed);
    window.get_by_label("共 1 個");
    assert_eq!(fake.asked(), ["run dev docker buildx history rm b2"]);
    fake.put("builds", "");
    click(&mut window, "清理…");
    click(&mut window, "刪除");
    idle(&mut window);
    until(&mut window, listed);
    assert_eq!(fake.asked().last().unwrap(), "run dev docker buildx history rm --all");
}

#[test]
fn docker_is_switched_off_after_a_question() {
    let fake = Fake::new();
    let mut window = with_containers(&fake);
    window.state_mut().page = Page::Machine("dev".into(), Tab::Settings);
    window.run_steps(2);
    click(&mut window, "停用…");
    window.get_by_label("要停用 dev 的 Docker 嗎？");
    assert_eq!(fake.asked().len(), 0);
    click(&mut window, "停用");
    idle(&mut window);
    assert_eq!(fake.asked(), ["docker dev off"]);
}

/// Whether a switch is on, and whether it can be used.
fn switch_is(window: &Harness<App>, name: &str) -> (bool, bool) {
    let all = window.get_all_by_label(name);
    let switch = all.map(|node| node.accesskit_node()).find(|node| node.role() == Role::CheckBox).expect(name);
    (switch.toggled() == Some(egui::accesskit::Toggled::True), !switch.is_disabled())
}

#[test]
fn the_switch_at_the_top_of_each_docker_page_switches_docker() {
    const SWITCH: &str = "dev 的 Docker";
    let fake = Fake::new();
    let mut window = with_containers(&fake);
    for shelf in Shelf::ALL {
        go(&mut window, Page::Docker(shelf));
        assert_eq!(switch_is(&window, SWITCH), (true, true), "{}", shelf.name());
    }
    fake.put("do", "until [ -e go ]; do sleep 0.02; done");
    click(&mut window, SWITCH);
    window.get_by_label("要停用 dev 的 Docker 嗎？");
    click(&mut window, "取消");
    assert_eq!((switch_is(&window, SWITCH), fake.asked().len()), ((true, true), 0));
    click(&mut window, SWITCH);
    click(&mut window, "停用");
    assert_eq!(switch_is(&window, SWITCH), (false, false), "it shows what it is about to be");
    fake.put("go", "");
    idle(&mut window);
    assert_eq!(switch_is(&window, SWITCH), (false, true), "it does not go back until vm.exe tells of it");
    window.get_by_label("dev 的 Docker 已停用");

    fs::remove_file(fake.folder.join("go")).unwrap();
    click(&mut window, SWITCH);
    assert_eq!(switch_is(&window, SWITCH), (true, false));
    fake.put("go", "");
    idle(&mut window);
    assert_eq!(switch_is(&window, SWITCH), (true, true));
    assert_eq!(fake.asked(), ["docker dev off", "docker dev on"]);
}

#[test]
fn the_switch_at_the_top_switches_kubernetes_in_one_machine() {
    const SWITCH: &str = "dev 的 Kubernetes";
    let fake = Fake::new();
    fake.machines(&[RUNNING]);
    let mut window = fake.open();
    click(&mut window, "Kubernetes");
    assert_eq!(switch_is(&window, SWITCH), (false, true));
    click(&mut window, SWITCH);
    idle(&mut window);
    assert_eq!(switch_is(&window, SWITCH), (true, true));
    click(&mut window, SWITCH);
    window.get_by_label("要停用 dev 的 Kubernetes 嗎？");
    click(&mut window, "停用");
    idle(&mut window);
    assert_eq!(switch_is(&window, SWITCH), (false, true));
    window.get_by_label("dev 的 Kubernetes 已停用");
    assert_eq!(fake.asked(), ["kubernetes dev on", "kubernetes dev off"]);
}

/// Switching off only stops them. "The first time" would mean that they are gone.
#[test]
fn what_is_switched_off_need_not_be_downloaded_again() {
    let fake = Fake::new();
    let dev = |from: &str, to: &str| RUNNING.replace(from, to);
    let (kept, docker, kubernetes) = ("不用再下載", "\"dockerInstalled\":false", "\"kubernetesInstalled\":false");
    fake.machines(&[&dev(docker, "\"dockerInstalled\":true").replace(kubernetes, "\"kubernetesInstalled\":true")]);
    let mut window = fake.open();
    until(&mut window, |app| app.machines.is_some());
    let pages = [
        (Page::Docker(Shelf::Containers), "dev 的 Docker 已停用"),
        (Page::Kube(Part::Workloads), "dev 的 Kubernetes 已停用"),
    ];
    for (page, title) in pages {
        go(&mut window, page);
        window.get_by_label(title);
        window.get_by_label_contains(kept);
        assert!(window.query_by_label_contains("第一次").is_none());
    }
    window.get_by_label_contains("Docker 會一起啟用。");
    go(&mut window, Page::Machine("dev".into(), Tab::Settings));
    assert_eq!(window.get_all_by_label_contains(kept).count(), 2);

    for (from, size) in [("", "約 230 MB"), (docker, "約 120 MB"), (kubernetes, "約 110 MB")] {
        fake.machines(&[&dev(from, &from.replace("false", "true"))]);
        go(&mut window, Page::Kube(Part::Workloads));
        let shown = |app: &App| {
            let its = &app.machines.as_ref().unwrap()[0];
            (its.docker_installed, its.kubernetes_installed) == (from == docker, from == kubernetes)
        };
        until(&mut window, shown);
        window.run_steps(2);
        window.get_by_label_contains(size);
    }
}

#[test]
fn the_switch_at_the_top_switches_all_machines_of_a_cluster() {
    const SWITCH: &str = "叢集 kube";
    let fake = Fake::new();
    let mut window = with_cluster(&fake);
    assert_eq!(switch_is(&window, SWITCH), (true, true));
    click(&mut window, SWITCH);
    window.get_by_label("會把 kube-1、kube-2、kube-3 關機。裡面的東西都會留著，重新啟用時會一起開機。");
    click(&mut window, "停用");
    idle(&mut window);
    fake.machines(&[&node(1, true, false), &node(2, true, false)]);
    until(&mut window, |app| app.machines.iter().flatten().all(|its| its.power == Power::Off));
    assert_eq!(switch_is(&window, SWITCH), (false, true));
    click(&mut window, SWITCH);
    idle(&mut window);
    assert_eq!(fake.asked(), ["cluster kube stop", "cluster kube start"]);
}

#[test]
fn docker_says_that_it_takes_kubernetes_with_it() {
    let fake = Fake::new();
    fake.machines(&[&RUNNING.replace(WITH_NEITHER, WITH_KUBERNETES)]);
    let mut window = fake.open();
    go(&mut window, Page::Machine("dev".into(), Tab::Settings));
    window.get_all_by_label("停用…").next().unwrap().click();
    window.run_steps(3);
    window.get_by_label_contains("要停用 dev 的 Docker 嗎？");
    window.get_by_label_contains("Kubernetes 會一起停用，之後要另外啟用。");
}

#[test]
fn a_machine_that_shuts_down_takes_no_orders_for_docker() {
    let fake = Fake::new();
    fake.put(
        "do",
        "until [ -e go ]; do sleep 0.02; done; echo '{\"event\":\"error\",\"code\":\"still on\"}' >&2; exit 1",
    );
    let mut window = with_containers(&fake);
    window.state_mut().start("dev", Work::Stop);
    window.run_steps(3);
    window.get_by_label("正在關機…");
    assert!(table(&window).is_empty() && window.query_by_label("新增容器").is_none());

    fake.put("go", "");
    idle(&mut window);
    window.get_by_label_contains("等了很久還沒關機");
    until(&mut window, docker_is_seen);
    assert_eq!(table(&window).len(), 6, "it is still on, and so is Docker");

    let off = STOPPED.replace("build", "dev").replace("debian", "ubuntu").replace(WITH_DOCKER.0, WITH_DOCKER.1);
    fake.machines(&[&off]);
    until(&mut window, |app| app.find("dev").unwrap().power == Power::Off);
    window.get_by_label("dev 沒有開機");
    assert!(window.query_by_label_contains("等了很久").is_none(), "it did shut down after all");
}

#[test]
fn what_docker_lacks_is_told_and_can_be_done() {
    let fake = Fake::new();
    let mut window = fake.open();
    assert!(window.query_by_label("容器").is_none(), "there is no machine that could have Docker");
    let off = STOPPED.replace(WITH_DOCKER.0, WITH_DOCKER.1);
    fake.machines(&[&off]);
    until(&mut window, |app| app.find("build").is_some());
    click(&mut window, "容器");
    window.get_by_label("build 沒有開機");
    assert_eq!(fake.follows("docker build watch"), 0);
    window.get_all_by_label("開機").last().unwrap().click();
    window.run_steps(3);
    idle(&mut window);

    fake.containers(&NO_CONTAINERS.replace("true", "false"));
    fake.machines(&[&off
        .replace("stopped", "running")
        .replace("\"ready\":false", "\"ready\":true")
        .replace("\"ports\"", "\"load\":1,\"heldMB\":9,\"ports\"")]);
    until(&mut window, docker_is_seen);
    window.get_by_label("正在等 Docker 啟動…");
    *window.state_mut().docker.as_mut().unwrap().1.told.lock().unwrap() -= Duration::from_secs(60);
    window.run_steps(2);
    click(&mut window, "重新啟動 Docker");
    idle(&mut window);
    until(&mut window, docker_is_seen);
    window.get_by_label("正在等 Docker 啟動…");
    assert_eq!(fake.asked(), ["start build", "run build sudo systemctl restart docker.socket docker.service"]);
}

#[test]
fn a_machine_that_comes_on_does_not_take_the_place_of_the_one_that_is_shown() {
    let fake = Fake::new();
    let with_docker = |its: &str| its.replace(WITH_DOCKER.0, WITH_DOCKER.1);
    let (build, dev) = (with_docker(STOPPED), with_docker(RUNNING));
    fake.machines(&[&build, &dev]);
    let mut window = fake.open();
    click(&mut window, "容器");
    until(&mut window, docker_is_seen);
    click(&mut window, "新增容器");
    write(&mut window, "要執行的映像檔", "nginx:alpine");
    fake.machines(&[&dev.replace("\"dev\"", "\"build\""), &dev]);
    until(&mut window, |app| app.find("build").unwrap().power == Power::On);
    window.run_steps(2);
    click(&mut window, "執行");
    idle(&mut window);
    assert!(fake.asked()[0].starts_with("run dev "), "{:?}", fake.asked());
}

#[test]
fn the_machine_whose_docker_is_shown_can_be_chosen() {
    let fake = Fake::new();
    let dev = RUNNING.replace(WITH_DOCKER.0, WITH_DOCKER.1);
    fake.machines(&[&dev, &dev.replace("\"dev\"", "\"work\"")]);
    let mut window = fake.open();
    until(&mut window, docker_is_seen);
    assert_eq!(window.state().docker_machine().unwrap().name, "dev");
    click(&mut window, "dev");
    click(&mut window, "work");
    until(&mut window, |app| app.docker.as_ref().is_some_and(|(name, _)| name == "work"));
    until(&mut window, |_| fake.follows("docker dev watch") == 0);
}

#[test]
fn the_containers_of_a_machine_can_be_seen_while_another_gets_docker() {
    let fake = Fake::new();
    fake.put("do", "until [ -e go ]; do sleep 0.02; done");
    let mut window = with_containers(&fake);
    fake.machines(&[&RUNNING.replace(WITH_DOCKER.0, WITH_DOCKER.1), &RUNNING.replace("\"dev\"", "\"work\"")]);
    until(&mut window, |app| app.find("work").is_some());
    window.state_mut().page = Page::Machine("work".into(), Tab::Settings);
    window.run_steps(2);
    click(&mut window, "啟用 Docker");
    assert!(table(&window).is_empty());
    click(&mut window, "work");
    click(&mut window, "dev");
    until(&mut window, docker_is_seen);
    assert_eq!(table(&window).len(), 6);
    fake.put("go", "");
    idle(&mut window);
}

#[test]
fn what_docker_writes_is_understood() {
    assert_eq!(read_time("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(read_time("2024-02-29T12:34:56.789Z"), Some(1_709_210_096));
    assert_eq!(read_time("2026-12-31T23:59:59Z"), Some(1_798_761_599));
    assert_eq!(read_time("0001-01-01T00:00:00Z"), None, "it never started");
    assert_eq!(read_time("soon"), None);
    for (typed, right) in [
        ("C:\\a b\\c:/data", Some("/mnt/c/a b/c:/data")),
        ("c:/x:/data:ro", Some("/mnt/c/x:/data:ro")),
        ("files:/data", Some("files:/data")),
        ("/home/me:/data", Some("/home/me:/data")),
        ("D:\\x:/data", None),
        ("/data", None),
        (":/data", None),
        ("C:\\data", None),
        ("é", None),
        ("", None),
    ] {
        assert_eq!(read_mount(typed).as_deref(), right, "{typed}");
    }
}

/// So many that drawing all of them would be felt.
const WITH_NEITHER: &str = "\"docker\":false,\"dockerInstalled\":false,\"kubernetes\":false,\"kubernetesInstalled\":false,\"kubernetesNodes\":0";
const WITH_KUBERNETES: &str = "\"docker\":true,\"dockerInstalled\":true,\"names\":true,\"kubernetes\":true,\"kubernetesInstalled\":true,\"kubernetesNodes\":0";
/// The nodes are containers.
const WITH_NODES: &str = "\"docker\":true,\"dockerInstalled\":true,\"names\":true,\"kubernetes\":true,\"kubernetesInstalled\":true,\"kubernetesNodes\":3";

/// A machine of the cluster "kube".
fn node(number: u32, made: bool, on: bool) -> String {
    let its = if on { RUNNING } else { STOPPED };
    let its = its.replace("\"cluster\":\"\"", "\"cluster\":\"kube\",\"names\":true");
    let its = its.replace("\"madeForCluster\":false", &format!("\"madeForCluster\":{made}"));
    let its = its.replace("\"kubernetes\":false", &format!("\"kubernetes\":{}", number == 1));
    let name = format!("\"name\":\"kube-{number}\"");
    its.replace("\"name\":\"dev\"", &name).replace("\"name\":\"build\"", &name)
}

fn kube_is_seen(app: &App) -> bool {
    app.kube().is_some()
}

/// A window that shows the workloads of the cluster "kube", which has three machines.
fn with_cluster(fake: &Fake) -> Harness<'static, App> {
    fake.machines(&[&node(1, true, true), &node(2, true, true), &node(3, false, true)]);
    let mut window = fake.open();
    click(&mut window, "Kubernetes");
    until(&mut window, kube_is_seen);
    window
}

#[test]
fn kubernetes_is_switched_on_with_one_click() {
    let fake = Fake::new();
    fake.put(
        "do",
        "echo '{\"event\":\"downloading\",\"code\":\"kubernetes\",\"percent\":37}' >&2; until [ -e go ]; do sleep 0.02; done",
    );
    fake.machines(&[RUNNING]);
    let mut window = fake.open();
    click(&mut window, "Kubernetes");
    window.get_by_label("在 dev 啟用 Kubernetes");
    window.get_by_label_contains("Docker 會一起啟用");
    click(&mut window, "啟用 Kubernetes");
    until(&mut window, |app| app.jobs["dev"].percent == Some(37));
    window.get_by_label("正在下載 Kubernetes…");
    window.get_by_label("可以關掉這個視窗，它會自己做完。");
    fake.machines(&[&RUNNING.replace(WITH_NEITHER, WITH_KUBERNETES)]);
    fake.put("go", "");
    idle(&mut window);
    until(&mut window, kube_is_seen);
    window.get_by_label("api");
    assert_eq!(fake.asked(), ["kubernetes dev on"]);
}

#[test]
fn why_kubernetes_could_not_be_installed_is_in_the_log_of_that_machine() {
    let fake = Fake::new();
    let log = fake.folder.join("b/kubernetes.log");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(&log, "curl: (6) Could not resolve host\n").unwrap();
    let said = format!("b: switching Kubernetes on in b failed: exit code 6\\nOutput: {}", log.display());
    fake.put(
        "do",
        &format!("printf '%s\\n' '{{\"event\":\"error\",\"code\":\"kubernetes\",\"text\":\"{said}\"}}' >&2; exit 1"),
    );
    let member = |name: &str| {
        node(2, true, true).replace("kube-2", name).replace("FOLDER", fake.folder.join(name).to_str().unwrap())
    };
    fake.machines(&[&member("a"), &member("b")]);
    let mut window = fake.open();
    click(&mut window, "Kubernetes");
    click(&mut window, "接著建立…");
    click(&mut window, "接著建立");
    idle(&mut window);
    window.get_by_label("Kubernetes 沒有設定好。看過記錄後可以再試一次。");
    click(&mut window, "看記錄");
    assert_eq!(window.state().page, Page::Machine("b".into(), Tab::Logs));
    window.get_by_label("curl: (6) Could not resolve host");
    assert_eq!(fake.asked(), ["cluster kube new --nodes 3 --os ubuntu --cpu 4 --mem 4096M --disk 40G a b"]);
}

#[test]
fn a_cluster_is_three_new_machines_if_the_user_says_nothing() {
    let fake = Fake::new();
    let mut window = fake.open();
    click(&mut window, "Kubernetes");
    click(&mut window, "建立叢集…");
    click(&mut window, "每個節點一台虛擬機");
    window.get_by_label("會新增 kube-1、kube-2、kube-3。每台都用滿時，記憶體共 9 GB。");
    click(&mut window, "建立");
    idle(&mut window);
    assert_eq!(fake.asked(), ["cluster kube new --nodes 3 --os ubuntu --cpu 1 --mem 3072M --disk 20G"]);
}

#[test]
fn a_cluster_is_in_one_new_machine_if_the_user_says_nothing() {
    let fake = Fake::new();
    fake.put("do", "until [ -e go ]; do sleep 0.02; done");
    let mut window = fake.open();
    click(&mut window, "Kubernetes");
    click(&mut window, "建立叢集…");
    window.get_by_label("會新增虛擬機 kube，在裡面下載約 240 MB。");
    click(&mut window, "建立");
    window.get_by_label_contains("然後建立叢集，做完前先不要關掉這個視窗。");
    fake.put("go", "");
    idle(&mut window);
    let new = "new kube --os ubuntu --user dev --cpu 2 --mem 4096M --disk 40G";
    assert_eq!(fake.asked(), [new, "kubernetes kube on --nodes 3"]);
}

#[test]
fn a_cluster_can_be_in_a_machine_that_is_there() {
    let fake = Fake::new();
    let named = |its: &str, name: &str| its.replace("\"dev\"", &format!("\"{name}\""));
    let own = named(&RUNNING.replace(WITH_NEITHER, WITH_KUBERNETES), "own");
    fake.machines(&[&RUNNING.replace(WITH_DOCKER.0, WITH_DOCKER.1), &own, &node(1, true, true)]);
    let mut window = fake.open();
    go(&mut window, Page::Cluster);
    click(&mut window, "新增一台");
    for name in ["own（已經有 Kubernetes）", "kube-1（已經是叢集的節點）"] {
        assert!(window.get_by_label(name).accesskit_node().is_disabled(), "{name}");
    }
    window.query_all_by_label("dev").last().unwrap().click();
    window.run_steps(3);
    window.get_by_label("會在 dev 裡下載約 130 MB。");
    window.state_mut().to_cluster.nodes = 5;
    window.run_steps(2);
    click(&mut window, "建立");
    idle(&mut window);
    assert_eq!(fake.asked(), ["kubernetes dev on --nodes 5"]);
}

/// A machine with the nodes of a Kubernetes as containers, and what Docker and Kubernetes say there.
fn with_nodes_inside(fake: &Fake) -> Harness<'static, App> {
    let with_nodes = CONTAINERS.replace("\"containers\":[\n", &format!("\"containers\":[{NODES}"));
    fake.containers(&with_nodes.replace("\"volumes\":[{", "\"volumes\":[{\"name\":\"0123\",\"project\":\"\"},{"));
    fake.machines(&[&RUNNING.replace(WITH_NEITHER, WITH_NODES)]);
    fake.open()
}

#[test]
fn nodes_that_are_containers_are_left_to_kubernetes() {
    let fake = Fake::new();
    let mut window = with_nodes_inside(&fake);
    click(&mut window, "容器");
    until(&mut window, docker_is_seen);
    window.get_by_label("3 個執行中，共 5 個");
    let volumes = |app: &App| app.docker().unwrap().volumes.iter().map(|its| its.name.clone()).collect::<Vec<_>>();
    assert_eq!(volumes(window.state()), ["old", "shop_data"]);
    click(&mut window, "Kubernetes 的容器");
    for name in ["k3d-vm-server-0", "k3d-vm-agent-0"] {
        window.get_by_label(name);
        assert!(window.query_by_label(&format!("刪除 {name}…")).is_none());
        assert!(window.query_by_label(&format!("停止 {name}")).is_none());
    }
    click(&mut window, "選取");
    click(&mut window, "全選");
    assert_eq!(window.state().chosen.as_ref().unwrap().len(), 5);
}

/// A node has images of its own, so what was built is not there until the user sends it.
#[test]
fn images_are_sent_to_nodes_that_are_containers() {
    let fake = Fake::new();
    let mut window = with_nodes_inside(&fake);
    go(&mut window, Page::Docker(Shelf::Images));
    until(&mut window, docker_is_seen);
    click(&mut window, "更多 nginx:alpine");
    click(&mut window, "送到 Kubernetes");
    idle(&mut window);
    click(&mut window, "選取");
    click(&mut window, "選取 nginx:alpine");
    click(&mut window, "選取 busybox:latest");
    click(&mut window, "送到 Kubernetes");
    idle(&mut window);
    let begin = "kubernetes dev load";
    assert_eq!(
        fake.asked(),
        [format!("{begin} nginx:alpine"), format!("{begin} nginx:alpine busybox:latest busybox:1.37")]
    );
}

#[test]
fn a_kubernetes_with_the_images_of_docker_needs_none_sent() {
    let fake = Fake::new();
    fake.machines(&[&RUNNING.replace(WITH_NEITHER, WITH_KUBERNETES)]);
    let mut window = fake.open();
    go(&mut window, Page::Docker(Shelf::Images));
    until(&mut window, docker_is_seen);
    click(&mut window, "更多 nginx:alpine");
    window.get_by_label("匯出…");
    assert!(window.query_by_label("送到 Kubernetes").is_none());
}

#[test]
fn kubernetes_is_deleted_after_a_question() {
    let fake = Fake::new();
    let mut window = with_nodes_inside(&fake);
    click(&mut window, "Kubernetes");
    until(&mut window, kube_is_seen);
    click(&mut window, "更多 dev");
    click(&mut window, "刪除 Kubernetes…");
    window.get_by_label_contains("救不回來");
    assert!(fake.asked().is_empty());
    click(&mut window, "刪除");
    idle(&mut window);
    assert_eq!(fake.asked(), ["kubernetes dev rm --yes"]);
}

#[test]
fn what_says_nothing_about_an_object_is_left_out() {
    let objects = read_objects(CONFIGMAPS.as_bytes()).unwrap();
    let about: Vec<_> = objects.all.iter().map(|its| about_object(its, &objects.columns)).collect();
    assert_eq!(about, ["kube-system · Data 2", "shop · Data 4", "shop · Data 1 · Note by Kubernetes"]);
    assert_eq!(read_objects(CONFIGMAPS.replace("cells", "cell").as_bytes()), None);
}

/// Also what Kubernetes itself needs, and what only this one knows.
#[test]
fn everything_in_kubernetes_can_be_seen_and_deleted() {
    let fake = Fake::new();
    let mut window = with_cluster(&fake);
    click(&mut window, "所有資源");
    until(&mut window, |app| app.types.as_ref().is_some_and(|(_, feed)| feed.seen.lock().unwrap().is_some()));
    window.get_by_label("CronTab");
    let high = |window: &Harness<App>, name: &str| window.get_by_label(name).rect().top();
    assert!(high(&window, "Secret") > high(&window, "StorageClass"), "what there is none of comes last");
    write(&mut window, "搜尋", "設定");
    assert!(window.query_by_label("CronTab").is_none());
    click(&mut window, "ConfigMap");
    until(&mut window, |app| app.objects.as_ref().is_some_and(|(_, feed)| feed.seen.lock().unwrap().is_some()));
    window.get_by_label("coredns");
    click(&mut window, "settings");
    until(&mut window, |app| app.object.as_ref().is_some_and(|(_, feed)| feed.ended()));
    window.get_by_label_contains("TZ: Asia/Taipei");
    click(&mut window, "狀況");
    until(&mut window, |app| app.object.as_ref().is_some_and(|(_, feed)| feed.ended()));
    window.get_by_label_contains("FailedScheduling");
    click(&mut window, "刪除 settings…");
    window.get_by_label("它在叢集 kube 的命名空間 shop。");
    click(&mut window, "刪除");
    idle(&mut window);
    assert_eq!(
        fake.asked(),
        [
            "run kube-1 kubectl get --output yaml configmaps settings --namespace shop",
            "run kube-1 kubectl delete configmaps settings --wait=false --namespace shop"
        ]
    );

    fake.put("configmaps", &CONFIGMAPS.replace('\n', "").replace("\"settings\"", "\"other\""));
    until(&mut window, |app| app.page == Page::Objects("configmaps".into()));
    window.get_by_label("other");
    click(&mut window, "刪除 coredns…");
    window.get_by_label_contains("Kubernetes 自己要用它");
    click(&mut window, "取消");
    assert_eq!(fake.follows("kubernetes kube-1 list configmaps"), 1);
    click(&mut window, "回到所有資源");
    until(&mut window, |_| fake.follows("kubernetes kube-1 list configmaps") == 0);
    click(&mut window, "工作負載");
    until(&mut window, |_| fake.follows("kubernetes kube-1 kinds") == 0);
}

#[test]
fn a_cluster_takes_machines_that_are_there_and_makes_the_rest() {
    let fake = Fake::new();
    let taken = node(1, false, true).replace("\"cluster\":\"kube\"", "\"cluster\":\"\"").replace("kube-1", "own");
    fake.machines(&[RUNNING, STOPPED, &taken, &node(2, true, true).replace("\"kube\"", "\"other\"")]);
    let mut window = fake.open();
    window.state_mut().apart = true;
    go(&mut window, Page::Cluster);
    window.get_by_label("它有自己的 Kubernetes。先停用，才能加入。");
    window.get_by_label("已經是叢集 other 的節點。");
    click(&mut window, "讓 dev 加入");
    click(&mut window, "讓 build 加入");
    write(&mut window, "叢集的名稱", "kube");
    // Another cluster has a machine with that name.
    window.get_by_label_contains("會新增 kube-1。");
    window.state_mut().to_cluster.system = "debian";
    click(&mut window, "建立");
    idle(&mut window);
    let asked = "cluster kube new --nodes 3 --os debian --cpu 1 --mem 3072M --disk 20G dev build";
    assert_eq!(fake.asked(), [asked]);
}

#[test]
fn more_machines_than_nodes_make_more_nodes() {
    let fake = Fake::new();
    let all = ["a", "b", "c", "d"].map(|name| STOPPED.replace("\"build\"", &format!("\"{name}\"")));
    fake.machines(&all.each_ref().map(String::as_str));
    let mut window = fake.open();
    window.state_mut().apart = true;
    go(&mut window, Page::Cluster);
    ["a", "b", "c", "d"].iter().for_each(|name| click(&mut window, &format!("讓 {name} 加入")));
    window.get_by_label_contains("不會新增虛擬機");
    click(&mut window, "建立");
    idle(&mut window);
    assert_eq!(fake.asked(), ["cluster kube new --nodes 4 --os ubuntu --cpu 1 --mem 3072M --disk 20G a b c d"]);
}

#[test]
fn only_what_was_made_for_a_cluster_is_deleted_with_it() {
    let fake = Fake::new();
    let mut window = with_cluster(&fake);
    window.get_by_label("3 個節點，2 個正常");
    click(&mut window, "更多 kube");
    click(&mut window, "刪除叢集…");
    window.get_by_label(
        "會刪除 kube-1、kube-2 和裡面所有的檔案，救不回來。kube-3 會留著，但裡面的 Kubernetes 和它的資料會移除。",
    );
    assert_eq!(fake.asked().len(), 0);
    click(&mut window, "刪除");
    idle(&mut window);
    assert_eq!(fake.asked(), ["cluster kube rm --yes"]);
}

#[test]
fn a_cluster_gets_more_nodes_that_are_like_those_it_has() {
    let fake = Fake::new();
    let mut window = with_cluster(&fake);
    click(&mut window, "更多 kube");
    click(&mut window, "增加節點…");
    window.get_by_label("叢集 kube 的節點");
    window.get_by_label_contains("不會新增虛擬機");
    window.state_mut().to_cluster.nodes = 4;
    window.run_steps(2);
    window.get_by_label_contains("會新增 kube-4。");
    click(&mut window, "接著建立");
    idle(&mut window);
    let asked = "cluster kube new --nodes 4 --os ubuntu --cpu 4 --mem 4096M --disk 40G kube-1 kube-2 kube-3";
    assert_eq!(fake.asked(), [asked]);

    click(&mut window, "更多 kube");
    click(&mut window, "增加節點…");
    go(&mut window, Page::Kube(Part::Nodes));
    window.state_mut().kube_of = None;
    click(&mut window, "kube");
    click(&mut window, "建立叢集…");
    click(&mut window, "每個節點一台虛擬機");
    window.get_by_label_contains("會新增 kube2-1、kube2-2、kube2-3。");
}

#[test]
fn a_machine_that_is_gone_is_not_asked_to_join() {
    let fake = Fake::new();
    fake.machines(&[RUNNING, STOPPED]);
    let mut window = fake.open();
    window.state_mut().apart = true;
    go(&mut window, Page::Cluster);
    click(&mut window, "讓 dev 加入");
    fake.machines(&[STOPPED]);
    until(&mut window, |app| app.find("dev").is_none());
    window.run_steps(2);
    click(&mut window, "建立");
    idle(&mut window);
    assert_eq!(fake.asked(), ["cluster kube new --nodes 3 --os ubuntu --cpu 1 --mem 3072M --disk 20G"]);
}

#[test]
fn a_name_that_vm_exe_refuses_cannot_be_given_to_a_cluster() {
    let fake = Fake::new();
    let mut window = fake.open();
    window.state_mut().apart = true;
    go(&mut window, Page::Cluster);
    let long = "a".repeat(30);
    for (name, why) in [("kube-", "頭尾不能是"), ("con", "Windows 把這個名稱留給自己用"), (&long, "最多 29 個字")]
    {
        window.state_mut().to_cluster.name = name.into();
        window.run_steps(2);
        window.get_by_label_contains(why);
        assert!(window.get_by_label("建立").accesskit_node().is_disabled());
    }
}

/// What the user is about to delete would be in another one.
#[test]
fn a_cluster_that_comes_on_does_not_take_the_place_of_the_one_that_is_shown() {
    let fake = Fake::new();
    let of = |name: &str, on| node(1, true, on).replace("\"kube\"", &format!("\"{name}\"")).replace("kube-1", name);
    fake.machines(&[&of("prod", true), &of("first", false)]);
    let mut window = fake.open();
    click(&mut window, "Kubernetes");
    until(&mut window, kube_is_seen);
    fake.machines(&[&of("prod", true), &of("first", true)]);
    until(&mut window, |app| app.find("first").unwrap().power == Power::On);
    click(&mut window, "刪除 api…");
    window.get_by_label("它在叢集 prod 的命名空間 shop。它的 Pod 會一起刪掉。服務、設定和資料會留著。");
    click(&mut window, "刪除");
    idle(&mut window);
    assert_eq!(fake.asked(), ["run prod kubectl delete --wait=false deployment/api --namespace shop"]);
}

#[test]
fn a_node_that_does_not_start_says_why_on_the_page_where_it_was_started() {
    let fake = Fake::new();
    fake.put("do", "echo '{\"event\":\"error\",\"code\":\"memory\",\"text\":\"no memory\"}' >&2; exit 1");
    fake.machines(&[&node(1, true, true), &node(2, true, true), &node(3, true, false)]);
    let mut window = fake.open();
    click(&mut window, "Kubernetes");
    until(&mut window, kube_is_seen);
    click(&mut window, "節點");
    click(&mut window, "把 kube-3 開機");
    idle(&mut window);
    window.get_by_label_contains("Windows 剩下的記憶體不夠");
}

#[test]
fn kubernetes_waits_until_the_machine_is_free() {
    let fake = Fake::new();
    fake.put("do", "until [ -e go ]; do sleep 0.02; done");
    fake.machines(&[STOPPED]);
    let mut window = fake.open();
    click(&mut window, "開機");
    click(&mut window, "Kubernetes");
    window.get_by_label("正在開機…");
    assert!(window.get_by_label("啟用 Kubernetes").accesskit_node().is_disabled());
    fake.put("go", "");
    idle(&mut window);
    click(&mut window, "啟用 Kubernetes");
    idle(&mut window);
    assert_eq!(fake.asked(), ["start build", "kubernetes build on"]);
}

#[test]
fn a_cluster_is_switched_on_as_a_whole() {
    let fake = Fake::new();
    fake.machines(&[&node(1, true, false), &node(2, true, false)]);
    let mut window = fake.open();
    click(&mut window, "Kubernetes");
    window.get_by_label("kube 沒有開機");
    click(&mut window, "開機");
    idle(&mut window);
    assert_eq!(fake.asked(), ["cluster kube start"]);
}

#[test]
fn workloads_are_changed_and_lead_to_their_pods() {
    let fake = Fake::new();
    let mut window = with_cluster(&fake);
    click(&mut window, "api 多一個 Pod");
    idle(&mut window);
    click(&mut window, "db 少一個 Pod");
    idle(&mut window);
    assert!(window.query_by_label("collector 多一個 Pod").is_none(), "it runs once on each node");
    click(&mut window, "更多 api");
    click(&mut window, "重新啟動");
    idle(&mut window);
    click(&mut window, "刪除 api…");
    click(&mut window, "刪除");
    idle(&mut window);
    let all = [
        "run kube-1 kubectl scale --replicas=3 deployment/api --namespace shop",
        "run kube-1 kubectl scale --replicas=0 statefulset/db --namespace shop",
        "run kube-1 kubectl rollout restart deployment/api --namespace shop",
        "run kube-1 kubectl delete --wait=false deployment/api --namespace shop",
    ];
    assert_eq!(fake.asked(), all);
    click(&mut window, "api");
    assert_eq!(window.state().page, Page::Kube(Part::Pods));
    window.get_by_label("api-7d9f8b6c5-k2v8x");
    assert!(window.query_by_label("db-0").is_none());
}

#[test]
fn a_pod_shows_its_log_or_why_it_does_not_run() {
    let fake = Fake::new();
    let mut window = with_cluster(&fake);
    assert_eq!(fake.follows("kubernetes kube-1 watch"), 1);
    click(&mut window, "Pod");
    click(&mut window, "api-7d9f8b6c5-k2v8x");
    until(&mut window, |app| app.pod_log.as_ref().is_some_and(|(_, feed)| !feed.seen.lock().unwrap().lines.is_empty()));
    window.get_by_label("ready");
    assert_eq!(fake.asked(), ["kubernetes kube-1 logs shop api-7d9f8b6c5-k2v8x api proxy"]);
    click(&mut window, "回到 Pod");
    click(&mut window, "db-0");
    until(&mut window, |app| app.pod_about.as_ref().is_some_and(|(_, feed)| feed.ended()));
    window.get_by_label_contains("3 Insufficient memory");
    assert!(window.state().pod_log.is_none());
    click(&mut window, "刪除 db-0…");
    click(&mut window, "刪除");
    idle(&mut window);
    assert_eq!(fake.asked().last().unwrap(), "run kube-1 kubectl delete pod db-0 --namespace shop --wait=false");
    fake.kube(&KUBE.replace("db-0", "db-1"));
    until(&mut window, |app| app.page == Page::Kube(Part::Pods));
    go(&mut window, Page::Settings);
    assert!(window.state().kube.is_none(), "nobody looks at it");
}

/// Each time would be another login to the machine, and the text would be gone for a moment.
#[test]
fn the_log_of_a_pod_that_is_done_is_read_once() {
    let fake = Fake::new();
    let ends = PROGRAM.replace("\tfollow log ;;\n\"run kubectl\"", "\tcat log; exit ;;\n\"run kubectl\"");
    assert_ne!(ends, PROGRAM);
    fake.program(&ends);
    fake.kube(&KUBE.replace("\"db-0\",\"state\":\"Pending\"", "\"db-0\",\"state\":\"Completed\""));
    let mut window = with_cluster(&fake);
    click(&mut window, "Pod");
    for (pod, times) in [("db-0", 1), ("collector-4kq2z", 2)] {
        click(&mut window, pod);
        click(&mut window, "記錄");
        let ended = |app: &App| app.pod_log.as_ref().is_some_and(|(_, feed)| feed.ended());
        until(&mut window, ended);
        window.state_mut().pod_log.as_mut().unwrap().1.since = Instant::now() - Duration::from_secs(10);
        window.run_steps(5);
        until(&mut window, ended);
        let asked = fake.asked();
        assert_eq!(asked.iter().filter(|asked| asked.contains(pod)).count(), times, "{pod}: {asked:?}");
        click(&mut window, "回到 Pod");
    }
}

#[test]
fn what_kubernetes_says_about_a_pod_can_be_read_again() {
    let fake = Fake::new();
    fake.put("about", "Events: none\n");
    let mut window = with_cluster(&fake);
    click(&mut window, "Pod");
    click(&mut window, "db-0");
    let read = |app: &App| app.pod_about.as_ref().is_some_and(|(_, feed)| feed.ended());
    until(&mut window, read);
    window.run_steps(2);
    window.get_by_label("Events: none");
    fake.put("about", "Events: image pulled\n");
    click(&mut window, "重新整理");
    until(&mut window, read);
    window.run_steps(2);
    window.get_by_label("Events: image pulled");

    fake.put("about", "Ready: True\n");
    fake.kube(&KUBE.replace("\"Pending\",\"ready\":0", "\"Pending\",\"ready\":1"));
    until(&mut window, |app| app.kube().is_some_and(|kube| kube.pods.iter().all(|pod| pod.ready > 0)));
    until(&mut window, read);
    window.run_steps(2);
    window.get_by_label("Ready: True");
}

#[test]
fn one_namespace_can_be_shown() {
    let fake = Fake::new();
    let mut window = with_cluster(&fake);
    let own = window.get_by_label("collector").accesskit_node().bounding_box().unwrap().y0;
    let of_kubernetes = window.get_by_label("coredns").accesskit_node().bounding_box().unwrap().y0;
    assert!(own < of_kubernetes, "what Kubernetes needs comes last");
    click(&mut window, "全部命名空間");
    click(&mut window, "shop");
    assert!(window.query_by_label("collector").is_none());
    window.get_by_label("api");
    // It has nothing any more.
    fake.kube(&KUBE.replace("\"shop\"", "\"store\""));
    until(&mut window, |app| app.kube_space.is_empty());
    window.get_by_label("collector");
}

#[test]
fn services_with_a_page_have_a_name_for_it() {
    let fake = Fake::new();
    let mut window = with_cluster(&fake);
    click(&mut window, "服務");
    window.get_by_label("用瀏覽器開啟 api.shop.k8s.localhost");
    assert!(window.get_by_label("刪除 kubernetes…").accesskit_node().is_disabled());
    fake.machines(&[&node(1, true, true).replace("\"names\":true", "\"names\":false")]);
    until(&mut window, |app| !app.find("kube-1").unwrap().names);
    assert!(window.query_by_label_contains("api.shop.k8s.localhost").is_none(), "it leads nowhere");
}

#[test]
fn a_yaml_file_goes_to_the_server() {
    let fake = Fake::new();
    let yaml = fake.folder.join("shop.yaml");
    fs::write(&yaml, "kind: Service\n").unwrap();
    fake.put("do", "cat >applied");
    fake.machines(&[&RUNNING.replace(WITH_NEITHER, WITH_KUBERNETES)]);
    let mut window = fake.open_soon(Some(yaml));
    until(&mut window, |app| app.machines.is_some());
    click(&mut window, "Kubernetes");
    until(&mut window, kube_is_seen);
    click(&mut window, "套用 YAML…");
    done(&mut window, &fake, 1);
    assert_eq!(fake.asked(), ["run dev kubectl apply --filename -"]);
    assert_eq!(fs::read_to_string(fake.folder.join("applied")).unwrap(), "kind: Service\n");
}

#[test]
fn a_warning_is_not_taken_for_what_went_wrong() {
    let fake = Fake::new();
    let yaml = fake.folder.join("shop.yaml");
    fs::write(&yaml, "kind: Service\n").unwrap();
    let said = [
        "Warning: policy/v1beta1 PodDisruptionBudget is deprecated",
        "E0101 08:15:36.141576    2953 memcache.go:265] couldn't get current server API group list",
        "Error from server (NotFound): namespaces \"shop\" not found",
    ];
    fake.put("do", &format!("printf '%s\\n' '{}' >&2; exit 1", said.join("' '").replace("couldn't", "could not")));
    fake.machines(&[&RUNNING.replace(WITH_NEITHER, WITH_KUBERNETES)]);
    let mut window = fake.open_soon(Some(yaml));
    until(&mut window, |app| app.machines.is_some());
    click(&mut window, "Kubernetes");
    until(&mut window, kube_is_seen);
    click(&mut window, "套用 YAML…");
    until(&mut window, |app| !app.failures.is_empty());
    window.get_by_label(&format!("shop.yaml：{}", said[2]));
}

#[test]
fn a_kubernetes_that_does_not_answer_yet_is_waited_for() {
    let fake = Fake::new();
    fake.kube(NO_KUBE);
    fake.machines(&[&RUNNING.replace(WITH_NEITHER, WITH_KUBERNETES)]);
    let mut window = fake.open();
    click(&mut window, "Kubernetes");
    until(&mut window, kube_is_seen);
    window.get_by_label("正在等 Kubernetes 啟動…");
    fake.kube(KUBE);
    until(&mut window, |app| app.kube().is_some_and(|kube| kube.on));
    window.get_by_label("api");

    let hours = Duration::from_secs(7200);
    let feed = &mut window.state_mut().kube.as_mut().unwrap().1;
    feed.since -= hours;
    *feed.told.lock().unwrap() -= hours;
    fake.kube(NO_KUBE);
    until(&mut window, |app| app.kube().is_some_and(|kube| !kube.on));
    window.get_by_label("正在等 Kubernetes 啟動…");

    *window.state_mut().kube.as_mut().unwrap().1.told.lock().unwrap() -= hours;
    window.run_steps(2);
    click(&mut window, "重新啟動 Kubernetes");
    idle(&mut window);
    until(&mut window, kube_is_seen);
    window.get_by_label("正在等 Kubernetes 啟動…");
}

#[test]
fn the_containers_of_kubernetes_are_left_to_it() {
    let fake = Fake::new();
    fake.containers(&CONTAINERS.replace("\"containers\":[\n", &format!("\"containers\":[{OF_KUBERNETES}")));
    let mut window = with_containers(&fake);
    window.get_by_label("3 個執行中，共 5 個");
    assert!(window.query_by_label("shop/job-1/job").is_none());
    click(&mut window, "Kubernetes 的容器");
    click(&mut window, "清理…");
    assert!(window.query_by_label_contains("job-1/job、").is_none());
    click(&mut window, "取消");
    for name in ["shop/api-7d9f8b6c5-k2v8x/api", "shop/job-1/job"] {
        assert!(window.query_by_label(&format!("刪除 {name}…")).is_none());
        assert!(window.query_by_label(&format!("停止 {name}")).is_none());
        assert!(window.query_by_label(&format!("啟動 {name}")).is_none());
    }
    click(&mut window, "選取");
    click(&mut window, "全選");
    assert_eq!(window.state().chosen.as_ref().unwrap().len(), 5);
    click(&mut window, "完成");
    click(&mut window, "shop/api-7d9f8b6c5-k2v8x/api");
    assert_eq!(window.state().page, Page::Container("kkk".into()));
    window.get_by_label("開啟終端機");
    assert!(window.query_by_label("停止").is_none());
}

#[test]
fn hundreds_of_containers_are_as_fast_as_a_few() {
    let line = CONTAINERS.lines().nth(2).unwrap();
    let many: Vec<_> = (0..500)
        .map(|n| line.replace("\"bbb\"", &format!("\"{n:03}\"")).replace("web", &format!("web-{n:03}")))
        .collect();
    let fake = Fake::new();
    let mut window = with_containers(&fake);
    fake.containers(&CONTAINERS.replace(line, &many.join("")));
    until(&mut window, |app| app.docker().is_some_and(|docker| docker.containers.len() > 500));
    let shown = window.query_all_by_label_contains("停止 web-").count();
    assert!((5..40).contains(&shown), "{shown} lines are drawn");
}

#[test]
fn a_log_without_end_does_not_fill_the_memory() {
    let mut tail = Tail::default();
    (0..Tail::LINES + 10).for_each(|number| tail.add(format!("\x1b[32m{number}\x1b[0m\r\n").as_bytes()));
    assert_eq!((tail.lines.len(), tail.lines[0].as_str()), (Tail::LINES, "10"));
    (0..200).for_each(|_| tail.add(&[b'x'; 64 << 10]));
    assert!(tail.lines.len() <= 64, "{} long lines are kept", tail.lines.len());
}

#[test]
fn what_windows_has_left_is_always_shown() {
    let fake = Fake::new();
    fake.machines(&[RUNNING]);
    let mut window = fake.open();
    for page in [Page::New, Page::Settings, Page::Machine("dev".into(), Tab::Overview)] {
        window.state_mut().page = page;
        window.run_steps(2);
        for text in ["這台電腦的 CPU 23%", "記憶體 剩 2.4 GB，共 12 GB", "C 槽 剩 4.2 GB，共 120 GB"] {
            window.get_by_label(text);
        }
    }
}

#[test]
fn a_log_is_followed_while_it_is_shown() {
    let fake = Fake::new();
    fake.machines(&[RUNNING]);
    fake.put("init.log", "\x1b[32mGet:1\x1b[0m archive\r\n 10%\r 90%\r\ndone\n");
    let mut window = fake.open();
    window.state_mut().page = Page::Machine("dev".into(), Tab::Logs);
    window.run_steps(2);
    window.get_by_label("Get:1 archive");
    window.get_by_label(" 90%");
    fake.put("init.log", "another run\n");
    until(&mut window, |_| true);
    std::thread::sleep(Duration::from_secs(1));
    window.run_steps(2);
    window.get_by_label("another run");
    assert!(window.query_by_label("done").is_none());
    click(&mut window, "開機");
    window.get_by_label("還沒有記錄。");
}

#[test]
fn text_for_a_terminal_becomes_plain() {
    for (raw, right) in [
        ("a\x1b[1;31mb\x1b[0mc", "abc"),
        ("\x1b]0;title\x07x\x1b]8;;http://a\x1b\\y", "xy"),
        ("first\nold\rnew\r\r\nlast", "first\nnew\nlast"),
        ("\x1b(Ba\tb\x08", "a    b"),
        ("half \x1b[", "half "),
        ("中文\r\n", "中文\n"),
    ] {
        assert_eq!(plain(raw), right, "{raw:?}");
    }
}

#[test]
fn what_the_user_types_is_checked() {
    assert_eq!(read_port(" 3000 "), Some((3000, 3000)));
    assert_eq!(read_port("8080:80"), Some((8080, 80)));
    for wrong in ["", "0", "80:0", ":80", "80:", "65536", "a", "1:2:3", "-1"] {
        assert_eq!(read_port(wrong), None, "{wrong}");
    }
    for right in ["", "a", "dev-2", "0"] {
        assert_eq!(name_problem(right), None, "{right}");
    }
    for wrong in ["-a", "a-", "A", "a_b", "é", &"a".repeat(33)] {
        assert!(name_problem(wrong).is_some(), "{wrong}");
    }
    assert!(user_problem("_me-2").is_none());
    assert!(["2me", "-me", "Me"].iter().all(|name| user_problem(name).is_some()));
}

#[test]
fn machines_that_make_no_sense_are_not_shown() {
    assert_eq!(read_machines("[]"), Some(Vec::new()));
    assert_eq!(read_machines(&format!("[{RUNNING}]")).unwrap()[0].ports.len(), 3);
    assert_eq!(read_machines(&format!("[{RUNNING}]").replace("\"cpus\"", "\"cores\"")), None);
    assert_eq!(read_machines("{}"), None);
    assert_eq!(read_machines("[{"), None);
}

/// `image.go` has the systems of vm.exe, and the README how big they are.
#[test]
fn the_systems_are_those_of_vm_exe() {
    let image = fs::read_to_string("../image.go").unwrap();
    let names: Vec<_> = image.split("title: \"").skip(1).map(|rest| rest.split('"').next().unwrap()).collect();
    assert_eq!(names, SYSTEMS.map(|(_, name, _)| name));
    let readme = fs::read_to_string("../README.md").unwrap();
    for (system, name, megabytes) in SYSTEMS {
        let line = readme.lines().find(|line| line.starts_with(&format!("| `{system}`"))).expect(system);
        assert!(line.contains(&format!("| {name} | {megabytes} MB |")), "{line}");
    }
}

/// Draws a page as the real window does, for people to look at: pictures/NAME.png.
fn picture(fake: &Fake, name: &str, theme: Theme, size: egui::Vec2, prepare: impl FnOnce(&mut App)) {
    let egui = Context::default();
    look::set_up(&egui, fonts());
    let mut app = fake.app(None);
    let begin = Instant::now();
    while app.trouble.is_none() && (app.machines.is_none() || app.about.is_none()) {
        assert!(begin.elapsed() < Duration::from_secs(10));
        app.hear();
        std::thread::sleep(Duration::from_millis(5));
    }
    prepare(&mut app);
    let (wide, high) = (size.x as usize, size.y as usize);
    let mut pixels = vec![[0u8; 4]; wide * high];
    let mut renderer = EguiSoftwareRender::new(ColorFieldOrder::Rgba).with_caching(false);
    for _ in 0..4 {
        let mut input =
            RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)), ..Default::default() };
        input.system_theme = Some(theme);
        input.viewports.entry(ViewportId::ROOT).or_default().native_pixels_per_point = Some(1.0);
        let out = egui.run_ui(input, |ui| app.ui(ui));
        let shapes = egui.tessellate(out.shapes, 1.0);
        renderer.render(&mut BufferMutRef::new(&mut pixels, wide, high), &shapes, &out.textures_delta, 1.0);
    }
    fs::create_dir_all("pictures").unwrap();
    let file = fs::File::create(Path::new("pictures").join(format!("{name}.png"))).unwrap();
    let mut encoder = png::Encoder::new(file, wide as u32, high as u32);
    encoder.set_color(png::ColorType::Rgba);
    pixels.iter_mut().for_each(|pixel| pixel[3] = 255);
    encoder.write_header().unwrap().write_image_data(pixels.as_flattened()).unwrap();
    let first = pixels[wide * high - 1];
    assert!(pixels.iter().filter(|pixel| **pixel != first).count() > wide * high / 100, "{name} is empty");
}

#[test]
fn a_graph_stays_in_its_place_when_two_samples_come_at_once() {
    let egui = Context::default();
    let size = vec2(400.0, 100.0);
    let input = RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)), ..Default::default() };
    let mut place = Rect::NOTHING;
    let out = egui.run_ui(input, |ui| {
        place = ui.available_rect_before_wrap();
        look::graph(
            ui,
            40.0,
            &[(0.1, 0.2), (0.5, 0.9), (0.500_01, 0.91), (0.500_01, 0.3), (1.0, 0.4)],
            egui::Color32::BLUE,
        );
    });
    let place = place.expand(3.0);
    for shape in egui.tessellate(out.shapes, 1.0) {
        let egui::epaint::Primitive::Mesh(mesh) = shape.primitive else { continue };
        for corner in mesh.vertices {
            assert!(place.contains(corner.pos), "{:?} is not in {place:?}", corner.pos);
        }
    }
}

#[test]
fn every_page_can_be_drawn() {
    let size = vec2(1080.0, 720.0);
    let page = |name: &str, tab| Page::Machine(name.into(), tab);
    let fake = Fake::new();
    let kept = Fake::new();
    kept.machines(&[&RUNNING.replace("Installed\":false", "Installed\":true")]);
    fake.machines(&[RUNNING, STOPPED]);
    fake.put(
        "init.log",
        &(1..200).map(|n| format!("Get:{n} http://archive.ubuntu.com/ubuntu noble/main 套件\n")).collect::<String>(),
    );
    for (theme, suffix) in [(Theme::Dark, "dark"), (Theme::Light, "light")] {
        let draw = |name: &str, prepare: Box<dyn FnOnce(&mut App)>| {
            picture(&fake, &format!("{name}-{suffix}"), theme, size, prepare);
        };
        draw(
            "overview",
            Box::new(|app| {
                use crate::app::Sample;
                let now = Instant::now();
                let samples = (0..=120u64).rev().map(|ago| Sample {
                    at: now - Duration::from_secs(ago),
                    load: 20 + (ago * 37 % 23) as u32 + if ago % 40 < 6 { 45 } else { 0 },
                    held: 2650 - ago as u32 * 6,
                });
                app.samples.insert("dev".into(), samples.collect());
            }),
        );
        draw("stopped", Box::new(move |app| app.page = page("build", Tab::Overview)));
        draw("logs", Box::new(move |app| app.page = page("dev", Tab::Logs)));
        draw("size", Box::new(move |app| app.page = page("dev", Tab::Settings)));
        draw("docker-off", Box::new(|app| app.page = Page::Docker(Shelf::Containers)));
        draw("new", Box::new(|app| app.page = Page::New));
        draw("settings", Box::new(|app| app.page = Page::Settings));
        draw("delete", Box::new(|app| app.question = Some(Question::Delete("build".into()))));
    }
    let docker = Fake::new();
    let dev = RUNNING.replace(WITH_DOCKER.0, WITH_DOCKER.1);
    docker.machines(&[&dev, STOPPED]);
    let log = (1..80).map(|n| {
        format!("172.17.0.1 - - [31/Dec/2026:09:{:02}:12 +0000] \"GET /{n} HTTP/1.1\" 200 {}\n", n % 60, n * 37)
    });
    docker.put("log", &log.collect::<String>());
    let show = |page: Page, change: fn(&mut App)| {
        move |app: &mut App| {
            app.page = page;
            change(app);
            let ready = |app: &App| {
                app.docker().is_some()
                    && app.container_logs.as_ref().is_none_or(|(_, feed)| feed.seen.lock().unwrap().lines.len() > 70)
                    && app.inspected.as_ref().is_none_or(|(_, feed)| feed.ended())
                    && app.sizes.as_ref().is_none_or(|(_, feed)| feed.ended())
                    && app.builds.as_ref().is_none_or(|(_, feed)| feed.ended())
                    && app.build_log.as_ref().is_none_or(|(_, feed)| feed.ended())
                    && app.inside.as_ref().is_none_or(|its| its.feed.ended())
            };
            let begin = Instant::now();
            app.follow_docker();
            while !ready(app) && begin.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(5));
                app.follow_docker();
            }
        }
    };
    let web = || Page::Container("bbb".into());
    let small = vec2(820.0, 520.0);
    for (theme, suffix) in [(Theme::Dark, "dark"), (Theme::Light, "light")] {
        for (name, shelf) in [
            ("containers", Shelf::Containers),
            ("images", Shelf::Images),
            ("volumes", Shelf::Volumes),
            ("networks", Shelf::Networks),
            ("builds", Shelf::Builds),
        ] {
            picture(&docker, &format!("{name}-{suffix}"), theme, size, show(Page::Docker(shelf), |_| {}));
            picture(&docker, &format!("{name}-small-{suffix}"), theme, small, show(Page::Docker(shelf), |_| {}));
        }
        picture(&docker, &format!("container-log-{suffix}"), theme, size, show(web(), |_| {}));
        picture(
            &docker,
            &format!("container-info-{suffix}"),
            theme,
            if theme == Theme::Dark { size } else { small },
            show(web(), |app| app.view = View::Info),
        );
        picture(&docker, &format!("container-usage-{suffix}"), theme, size, show(web(), |app| app.view = View::Usage));
        picture(&docker, &format!("files-{suffix}"), theme, size, show(web(), |app| app.view = View::Files));
        let file =
            show(web(), |app| (app.view, app.path) = (View::Files, "/etc/nginx/conf.d/sites/shop/nginx.conf".into()));
        picture(&docker, &format!("file-{suffix}"), theme, small, file);
        let chosen = |app: &mut App| app.chosen = Some(["bbb", "ccc", "ddd", "eee"].map(String::from).into());
        let page = Page::Docker(Shelf::Containers);
        picture(&docker, &format!("containers-chosen-{suffix}"), theme, size, show(page, chosen));
        let build = Page::Build("b2".into(), "shop/web".into());
        picture(&docker, &format!("build-{suffix}"), theme, small, show(build, |_| {}));
        picture(&docker, &format!("project-{suffix}"), theme, size, show(Page::Project("shop".into()), |_| {}));
        picture(
            &docker,
            &format!("run-{suffix}"),
            theme,
            size,
            show(Page::Run, |app| {
                app.to_run.image = "nginx:alpine".into();
                app.to_run.mounts = "D:\\資料:/data".into();
            }),
        );
    }
    picture(
        &docker,
        "containers-busy-dark",
        Theme::Dark,
        size,
        show(Page::Docker(Shelf::Containers), |app| {
            app.sort = (Sort::Load, true);
            app.start("dev/+redis:8", Work::Pull("redis:8".into()));
            app.jobs.get_mut("dev/+redis:8").unwrap().percent = Some(42);
            let failure = Failure {
                text: "db：container is marked for removal".into(),
                again: vec![Work::Start],
                ..Failure::default()
            };
            app.failures.insert("dev/aaa".into(), failure);
        }),
    );
    docker.machines(&[&dev, &dev.replace("\"dev\"", "\"work\"")]);
    docker.containers(NO_CONTAINERS);
    picture(&docker, "containers-none-light", Theme::Light, size, show(Page::Docker(Shelf::Containers), |_| {}));

    let kube = Fake::new();
    kube.machines(&[&dev, &node(1, true, true), &node(2, true, true), &node(3, true, false)]);
    kube.put("log", &(1..80).map(|n| format!("api   GET /orders/{n} 200\n")).collect::<String>());
    kube.containers(&CONTAINERS.replace("\"containers\":[\n", &format!("\"containers\":[{OF_KUBERNETES}")));
    let of_kube = |page: Page, view: View| {
        move |app: &mut App| {
            (app.page, app.view) = (page, view);
            let ready = |app: &App| {
                app.kube().is_some()
                    && app.pod_log.as_ref().is_none_or(|(_, feed)| feed.seen.lock().unwrap().lines.len() > 70)
                    && app.pod_about.as_ref().is_none_or(|(_, feed)| feed.ended())
                    && app.types.as_ref().is_none_or(|(_, feed)| feed.seen.lock().unwrap().is_some())
                    && app.objects.as_ref().is_none_or(|(_, feed)| feed.seen.lock().unwrap().is_some())
                    && app.object.as_ref().is_none_or(|(_, feed)| feed.ended())
            };
            let begin = Instant::now();
            app.follow_kube();
            while !ready(app) && begin.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(5));
                app.follow_kube();
            }
        }
    };
    for (theme, suffix) in [(Theme::Dark, "dark"), (Theme::Light, "light")] {
        for (name, part) in [
            ("workloads", Part::Workloads),
            ("pods", Part::Pods),
            ("services", Part::Services),
            ("nodes", Part::Nodes),
            ("all", Part::All),
        ] {
            for (small_or_not, size) in [("", size), ("-small", small)] {
                let name = format!("kube-{name}{small_or_not}-{suffix}");
                picture(&kube, &name, theme, size, of_kube(Page::Kube(part), View::Log));
            }
        }
        let pod = |name: &str| Page::Pod("shop".into(), name.into());
        let (first, second) = (pod("api-7d9f8b6c5-k2v8x"), pod("db-0"));
        picture(&kube, &format!("pod-log-{suffix}"), theme, size, of_kube(first, View::Log));
        picture(&kube, &format!("pod-about-{suffix}"), theme, small, of_kube(second, View::Info));
        let objects = || of_kube(Page::Objects("configmaps".into()), View::Log);
        picture(&kube, &format!("objects-{suffix}"), theme, size, objects());
        picture(&kube, &format!("objects-small-{suffix}"), theme, small, objects());
        let object = Page::Object("configmaps".into(), "shop".into(), "settings".into());
        picture(&kube, &format!("object-{suffix}"), theme, size, of_kube(object, View::Files));
        for apart in [false, true] {
            for (small_or_not, size) in [("", size), ("-small", small)] {
                let name = format!("cluster{}{small_or_not}-{suffix}", if apart { "-apart" } else { "" });
                picture(&kube, &name, theme, size, |app| (app.page, app.apart) = (Page::Cluster, apart));
            }
        }
        picture(&kube, &format!("cluster-grow-{suffix}"), theme, size, |app| {
            app.grow_cluster(&Place::cluster("kube"));
            app.to_cluster.nodes = 4;
        });
        picture(&kube, &format!("kube-node-failed-{suffix}"), theme, size, |app| {
            of_kube(Page::Kube(Part::Nodes), View::Log)(app);
            let text = "Windows 剩下的記憶體不夠。先關掉一些程式，或把這台的記憶體調小。".into();
            app.failures.insert("kube-3".into(), Failure { text, again: vec![Work::Start], ..Failure::default() });
        });
        picture(&fake, &format!("kube-off-{suffix}"), theme, size, |app| app.page = Page::Kube(Part::Workloads));
        let pages = [("docker", Page::Docker(Shelf::Containers)), ("kube", Page::Kube(Part::Workloads))];
        for (name, page) in pages.into_iter().chain([("settings", Page::Machine("dev".into(), Tab::Settings))]) {
            picture(&kept, &format!("{name}-kept-{suffix}"), theme, size, |app| app.page = page);
        }
        picture(
            &kube,
            &format!("containers-kube-{suffix}"),
            theme,
            size,
            show(Page::Docker(Shelf::Containers), |app| app.closed.clear()),
        );
    }

    kube.machines(&[&node(2, true, true), &node(3, true, true)]);
    picture(&kube, "kube-unfinished-light", Theme::Light, size, |app| app.page = Page::Kube(Part::Workloads));

    let empty = Fake::new();
    picture(&empty, "kube-none-dark", Theme::Dark, size, |app| app.page = Page::Kube(Part::Workloads));
    empty.put("qemu", r#"{"path":""}"#);
    picture(&empty, "empty-dark", Theme::Dark, size, |_| {});
    empty.put("do", "echo '{\"event\":\"downloading\",\"code\":\"qemu\",\"percent\":37}' >&2; sleep 1");
    picture(&empty, "making-dark", Theme::Dark, size, |app| {
        app.make();
        while app.jobs.values().all(|job| job.percent.is_none()) {
            app.hear();
        }
    });
    picture(&fake, "small-light", Theme::Light, vec2(820.0, 520.0), |_| {});
}
