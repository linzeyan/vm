//! The window with a vm.exe that is a shell script: it says what a test wants, and remembers what it was asked.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{OnceLock, mpsc};
use std::time::{Duration, Instant};

use egui::{Context, RawInput, Rect, Theme, ViewportId, accesskit::Role, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};

use crate::app::{App, Page, Pick, Question, Tab};
use crate::host::{Host, Room, SYSTEMS, plain, read_machines};
use crate::look;
use crate::pages::{name_problem, read_port, user_problem};

/// `machines` is what `watch` prints when it changes. `do` runs for everything that is not a question.
const PROGRAM: &str = r#"#!/bin/sh
cd "$(dirname "$0")" || exit
[ "$1" = --json ] || exit 9
shift
case $1 in
watch)
	[ ! -e old ] || { echo '{"event":"error","code":"usage","text":"usage"}' >&2; exit 2; }
	exec 3<&0
	(cat <&3 >/dev/null; kill $$) &
	last=
	while :; do
		now=$(cat machines)
		[ "$now" = "$last" ] || { printf '%s\n' "$now"; last=$now; }
		sleep 0.02
	done ;;
version) cat version; exit ;;
qemu) [ $# = 1 ] && { cat qemu; exit; } ;;
esac
printf '%s\n' "$*" >>asked
. ./do
"#;

const RUNNING: &str = r#"{"name":"dev","system":"ubuntu","state":"running","cpus":4,"memoryMB":4096,"usedGB":12.34,"diskGB":40,"drive":"V:",
"resized":false,"init":"done","user":"me","script":"C:\\Users\\me\\setup.sh","folder":"FOLDER","load":37,"heldMB":2650,"ports":[
{"windows":3000,"machine":3000,"problem":"","added":false},{"windows":8080,"machine":80,"problem":"","added":true},
{"windows":5432,"machine":5432,"problem":"in use or reserved on Windows","added":false}]}"#;
const STOPPED: &str = r#"{"name":"build","system":"debian","state":"stopped","cpus":2,"memoryMB":2048,"usedGB":1.9,"diskGB":20,"drive":"",
"resized":false,"init":"","user":"dev","script":"","folder":"FOLDER","ports":[]}"#;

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
        fake.put("vm.exe", PROGRAM);
        fs::set_permissions(fake.folder.join("vm.exe"), fs::Permissions::from_mode(0o700)).unwrap();
        fake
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

    fn asked(&self) -> Vec<String> {
        fs::read_to_string(self.folder.join("asked")).unwrap().lines().map(String::from).collect()
    }

    fn app(&self, egui: Context, picks: Option<PathBuf>) -> App {
        let ((to, from), (chosen, picked)) = (mpsc::channel(), mpsc::channel());
        let host = Host { program: self.folder.join("vm.exe"), to, egui };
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
        let app = self.app(Context::default(), picks);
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

fn idle(window: &mut Harness<App>) {
    until(window, |app| app.jobs.is_empty());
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
    let watches = || {
        let all = fs::read_dir("/proc")
            .unwrap()
            .flatten()
            .filter_map(|process| fs::read(process.path().join("cmdline")).ok());
        let program = fake.folder.to_str().unwrap().to_string();
        all.filter(|line| String::from_utf8_lossy(line).contains(&program)).count()
    };
    assert!(watches() > 0);
    drop(window);
    // The thread notices it when there is news, and a real window takes its pipes along when it ends.
    fake.machines(&[STOPPED]);
    let begin = Instant::now();
    while watches() > 0 {
        assert!(begin.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(20));
    }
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
    let mut app = fake.app(egui.clone(), None);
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
fn every_page_can_be_drawn() {
    let size = vec2(1080.0, 720.0);
    let page = |name: &str, tab| Page::Machine(name.into(), tab);
    let fake = Fake::new();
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
        draw("new", Box::new(|app| app.page = Page::New));
        draw("settings", Box::new(|app| app.page = Page::Settings));
        draw("delete", Box::new(|app| app.question = Some(Question::Delete("build".into()))));
    }
    let empty = Fake::new();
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
