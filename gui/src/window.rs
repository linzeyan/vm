//! The window itself, drawn without a GPU.

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::Duration;

use egui::epaint::ClippedShape;
use egui::{Context, ViewportCommand, ViewportId};
use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
use egui_winit::accesskit_winit;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::platform::windows::IconExtWindows;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Icon, Window, WindowId};

use crate::app::{App, Choice, Page, Pick, Tab};
use crate::host::{self, Host, Wake};
use crate::look;
use crate::pages::INSTEAD;
use crate::tray::{self, Tray};

enum Event {
    /// The time to look is sooner than it was.
    Look,
    Chosen(Choice),
    Access(accesskit_winit::Event),
}

impl From<accesskit_winit::Event> for Event {
    fn from(event: accesskit_winit::Event) -> Self {
        Self::Access(event)
    }
}

struct Program {
    proxy: EventLoopProxy<Event>,
    wake: Arc<Wake>,
    app: App,
    /// Tells the app which file the user chose.
    chosen: Sender<(Pick, PathBuf)>,
    tray: Tray,
    view: Option<View>,
    /// Whether the window goes, now that nobody draws it.
    closed: bool,
    /// Whether the program ends, as soon as the files that it saves are complete.
    quits: bool,
}

struct View {
    window: Rc<Window>,
    surface: softbuffer::Surface<Rc<Window>, Rc<Window>>,
    input: egui_winit::State,
    renderer: EguiSoftwareRender,
    /// What the window looks like now.
    drawn: Option<(PhysicalSize<u32>, Vec<ClippedShape>)>,
}

pub fn run() {
    let instead = std::env::args_os().nth(1).is_some_and(|word| word == INSTEAD);
    if !instead && tray::show_other() {
        return;
    }
    let event_loop = EventLoop::with_user_event().build().expect("Windows gives us events");
    let proxy = event_loop.create_proxy();
    let tell = proxy.clone();
    let tray = Tray::new(move |choice| {
        let _ = tell.send_event(Event::Chosen(choice));
    });
    let tell = proxy.clone();
    let wake = Wake::new(move || {
        let _ = tell.send_event(Event::Look);
    });
    let (to, from) = mpsc::channel();
    let (chosen, picked) = mpsc::channel();
    let program = std::env::current_exe().map(|own| own.with_file_name("vm.exe")).unwrap_or_default();
    let home = std::env::home_dir().unwrap_or_default();
    let settings = host::settings_file(std::env::var_os("XDG_CONFIG_HOME"), home);
    let host = Host { program, settings, to, wake: wake.clone() };
    let app = App::new(host, from, Box::new(|_| {}), picked);
    let mut program = Program { proxy, wake, app, chosen, tray, view: None, closed: false, quits: false };
    event_loop.run_app(&mut program).expect("the window can be used");
}

impl Program {
    fn open(&mut self, event_loop: &ActiveEventLoop) {
        let mut view = View::new(event_loop, &self.proxy, &self.wake);
        self.app.pick = picker(view.window.clone(), self.chosen.clone(), self.wake.clone());
        view.draw(&mut self.app);
        view.window.set_visible(true);
        unsafe { SetForegroundWindow(handle(&view.window)) };
        self.view = Some(view);
    }

    fn quit(&mut self) {
        (self.closed, self.quits) = (true, true);
    }

    /// Opens the window if it is closed, and puts it in front of the others.
    fn show(&mut self, event_loop: &ActiveEventLoop) {
        (self.closed, self.quits) = (false, false);
        if self.view.is_none() {
            // vm.exe may have brought a new version of this program in the meantime.
            self.app.host.learn_about();
            self.open(event_loop);
        }
        let Some(view) = &self.view else { return };
        view.window.set_minimized(false);
        unsafe { SetForegroundWindow(handle(&view.window)) };
        view.window.focus_window();
    }
}

impl ApplicationHandler<Event> for Program {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.view.is_none() {
            self.open(event_loop);
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: Event) {
        match event {
            Event::Look => {}
            Event::Chosen(Choice::Open) => self.show(event_loop),
            Event::Chosen(Choice::Quit) => self.quit(),
            Event::Chosen(Choice::Do(machine, work)) => {
                self.app.start_from_menu(machine, work);
                self.wake.after(Duration::ZERO);
            }
            Event::Access(event) => {
                let Some(view) = self.view.as_mut().filter(|view| view.window.id() == event.window_id) else { return };
                match event.window_event {
                    accesskit_winit::WindowEvent::InitialTreeRequested => view.input.egui_ctx().enable_accesskit(),
                    accesskit_winit::WindowEvent::ActionRequested(request) => {
                        view.input.on_accesskit_action_request(request);
                    }
                    accesskit_winit::WindowEvent::AccessibilityDeactivated => view.input.egui_ctx().disable_accesskit(),
                }
                view.window.request_redraw();
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if std::mem::take(&mut self.closed) {
            self.app.rest();
            self.view = None;
        }
        if self.wake.is_due() {
            match &self.view {
                Some(view) if view.window.is_minimized() != Some(true) => view.window.request_redraw(),
                _ => self.app.hear(),
            }
        }
        if self.quits {
            self.tray.follow(None, None);
            if !self.app.is_saving() {
                event_loop.exit();
            }
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        }
        let unseen = self.view.as_ref().is_none_or(|view| view.window.is_minimized() == Some(true));
        if let Some(machine) = self.app.failed_from_menu.take()
            && unseen
        {
            self.app.page = Page::Machine(machine, Tab::Overview);
            self.show(event_loop);
        }
        let view = self.view.as_ref().map(|view| handle(&view.window));
        self.tray.follow(view, self.app.stays.then(|| self.app.menu()));
        event_loop.set_control_flow(self.wake.next().map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn window_event(&mut self, _: &ActiveEventLoop, window: WindowId, event: WindowEvent) {
        // Windows also tells about one that was closed.
        let Some(view) = self.view.as_mut().filter(|view| view.window.id() == window) else { return };
        match event {
            WindowEvent::CloseRequested if self.app.stays => self.closed = true,
            WindowEvent::CloseRequested => self.quit(),
            WindowEvent::RedrawRequested => {
                if view.draw(&mut self.app) {
                    self.quit();
                }
            }
            event => {
                if view.input.on_window_event(&view.window, &event).repaint {
                    view.window.request_redraw();
                }
            }
        }
    }
}

fn handle(window: &Window) -> HWND {
    match window.window_handle().map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Win32(its)) => its.hwnd.get() as HWND,
        _ => std::ptr::null_mut(),
    }
}

/// Asks for files with dialogs that belong to this window.
fn picker(owner: Rc<Window>, chosen: Sender<(Pick, PathBuf)>, wake: Arc<Wake>) -> Box<dyn Fn(Pick)> {
    Box::new(move |pick: Pick| {
        let dialog = rfd::FileDialog::new().set_parent(&owner);
        let (chosen, wake) = (chosen.clone(), wake.clone());
        thread::spawn(move || {
            let path = match pick {
                Pick::ScriptForNew | Pick::ScriptFor(_) => {
                    let dialog = dialog.set_title("選擇初始化腳本").add_filter("bash 腳本", &["sh"]);
                    dialog.add_filter("所有檔案", &["*"]).pick_file()
                }
                Pick::QemuFolder => dialog.set_title("選擇有 QEMU 的資料夾").pick_folder(),
                Pick::QemuZip => dialog.set_title("選擇 QEMU 的 zip").add_filter("zip", &["zip"]).pick_file(),
                Pick::Image(_) => {
                    let dialog = dialog.set_title("選擇映像檔").add_filter("映像檔", &["tar", "tar.gz", "tgz", "gz"]);
                    dialog.add_filter("所有檔案", &["*"]).pick_file()
                }
                Pick::Yaml(_) => {
                    let dialog = dialog.set_title("選擇要套用的 YAML").add_filter("YAML", &["yaml", "yml", "json"]);
                    dialog.add_filter("所有檔案", &["*"]).pick_file()
                }
                Pick::Save { ref name, .. } => dialog.set_title("存到哪裡").set_file_name(name).save_file(),
                Pick::FileFor { .. } => dialog.set_title("選擇要放進容器的檔案").pick_file(),
            };
            if let Some(path) = path {
                let _ = chosen.send((pick, path));
                wake.after(Duration::ZERO);
            }
        });
    })
}

/// Where a window is in the middle of what the taskbar leaves free, or nothing if it is too big for that.
fn middle(event_loop: &ActiveEventLoop, window: LogicalSize<f64>) -> Option<LogicalPosition<f64>> {
    const TITLE: f64 = 32.0;
    const TASKBAR: f64 = 48.0;
    let monitor = event_loop.primary_monitor()?;
    let screen = monitor.size().to_logical::<f64>(monitor.scale_factor());
    let left = (screen.width - window.width) / 2.0;
    let top = (screen.height - window.height - TITLE - TASKBAR) / 2.0;
    (left >= 0.0 && top >= 0.0).then(|| LogicalPosition::new(left, top))
}

impl View {
    fn new(event_loop: &ActiveEventLoop, proxy: &EventLoopProxy<Event>, wake: &Arc<Wake>) -> Self {
        let egui = Context::default();
        let fonts = std::env::var("WINDIR").unwrap_or("C:\\Windows".into()) + "\\Fonts";
        look::set_up(&egui, &fonts);
        let wake = wake.clone();
        egui.set_request_repaint_callback(move |info| wake.after(info.delay));

        let icon = Icon::from_resource(1, None).ok();
        let size = LogicalSize::new(1080.0, 720.0);
        let place = middle(event_loop, size);
        let mut attributes = Window::default_attributes()
            .with_title("vm")
            .with_inner_size(size)
            .with_min_inner_size(LogicalSize::new(820, 520))
            .with_maximized(place.is_none())
            .with_window_icon(icon)
            .with_visible(false);
        attributes.position = place.map(Into::into);
        let window = Rc::new(event_loop.create_window(attributes).expect("Windows opens a window"));
        let context = softbuffer::Context::new(window.clone()).expect("the window can be drawn");
        let surface = softbuffer::Surface::new(&context, window.clone()).expect("the window can be drawn");
        let scale = Some(window.scale_factor() as f32);
        let mut input = egui_winit::State::new(egui, ViewportId::ROOT, &window, scale, window.theme(), None);
        input.init_accesskit(event_loop, &window, proxy.clone());
        let renderer = EguiSoftwareRender::new(ColorFieldOrder::Bgra).with_caching(false);
        Self { window, surface, input, renderer, drawn: None }
    }

    /// Returns whether the program is to end.
    fn draw(&mut self, app: &mut App) -> bool {
        let size = self.window.inner_size();
        let (Some(width), Some(height)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return false;
        };
        let egui = self.input.egui_ctx().clone();
        let out = egui.run_ui(self.input.take_egui_input(&self.window), |ui| app.ui(ui));
        self.input.handle_platform_output(&self.window, out.platform_output);
        let commands = out.viewport_output.values().flat_map(|out| &out.commands);
        let ends = commands.into_iter().any(|command| *command == ViewportCommand::Close);
        self.surface.resize(width, height).expect("the window can be drawn");
        let mut buffer = self.surface.buffer_mut().expect("the window can be drawn");
        // The buffer still has the last picture, which Windows may have lost.
        let same = self.drawn.as_ref().is_some_and(|(before, shapes)| *before == size && *shapes == out.shapes);
        if !same || !out.textures_delta.is_empty() {
            self.drawn = Some((size, out.shapes.clone()));
            let shapes = egui.tessellate(out.shapes, out.pixels_per_point);
            // SAFETY: a pixel is a u32 for softbuffer and four bytes for the renderer.
            let pixels = unsafe { std::slice::from_raw_parts_mut(buffer.as_mut_ptr().cast(), buffer.len()) };
            let mut pixels = BufferMutRef::new(pixels, size.width as usize, size.height as usize);
            self.renderer.render(&mut pixels, &shapes, &out.textures_delta, out.pixels_per_point);
        }
        self.window.pre_present_notify();
        buffer.present().expect("the window can be drawn");
        ends
    }
}
