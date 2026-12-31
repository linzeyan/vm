//! The window itself, drawn without a GPU.

use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use egui::epaint::ClippedShape;
use egui::{Context, ViewportCommand, ViewportId};
use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
use egui_winit::accesskit_winit;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::platform::windows::IconExtWindows;
use winit::window::{Icon, Window, WindowId};

use crate::app::{App, Pick};
use crate::host::Host;
use crate::look;

enum Event {
    /// Draw the window again at this time.
    Repaint(Instant),
    Access(accesskit_winit::Event),
}

impl From<accesskit_winit::Event> for Event {
    fn from(event: accesskit_winit::Event) -> Self {
        Self::Access(event)
    }
}

struct Program {
    egui: Context,
    proxy: EventLoopProxy<Event>,
    repaint: Option<Instant>,
    view: Option<View>,
}

struct View {
    window: Rc<Window>,
    surface: softbuffer::Surface<Rc<Window>, Rc<Window>>,
    input: egui_winit::State,
    renderer: EguiSoftwareRender,
    app: App,
    /// What the window looks like now.
    drawn: Option<(PhysicalSize<u32>, Vec<ClippedShape>)>,
}

pub fn run() {
    let event_loop = EventLoop::with_user_event().build().expect("Windows gives us events");
    let (egui, proxy) = (Context::default(), event_loop.create_proxy());
    let fonts = std::env::var("WINDIR").unwrap_or("C:\\Windows".into()) + "\\Fonts";
    look::set_up(&egui, &fonts);
    let wake = proxy.clone();
    egui.set_request_repaint_callback(move |info| {
        let _ = wake.send_event(Event::Repaint(Instant::now() + info.delay.min(Duration::from_secs(3600))));
    });
    event_loop.run_app(&mut Program { egui, proxy, repaint: None, view: None }).expect("the window can be used");
}

impl ApplicationHandler<Event> for Program {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.view.is_none() {
            let mut view = View::new(event_loop, &self.egui, &self.proxy);
            view.draw(event_loop);
            view.window.set_visible(true);
            self.view = Some(view);
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, event: Event) {
        match event {
            Event::Repaint(at) => self.repaint = Some(self.repaint.map_or(at, |before| before.min(at))),
            Event::Access(event) => {
                let Some(view) = &mut self.view else { return };
                match event.window_event {
                    accesskit_winit::WindowEvent::InitialTreeRequested => self.egui.enable_accesskit(),
                    accesskit_winit::WindowEvent::ActionRequested(request) => {
                        view.input.on_accesskit_action_request(request);
                    }
                    accesskit_winit::WindowEvent::AccessibilityDeactivated => self.egui.disable_accesskit(),
                }
                view.window.request_redraw();
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let (Some(at), Some(view)) = (self.repaint, &mut self.view) {
            if at > Instant::now() {
                return event_loop.set_control_flow(ControlFlow::WaitUntil(at));
            }
            self.repaint = None;
            if view.window.is_minimized() == Some(true) {
                view.app.hear();
            } else {
                view.window.request_redraw();
            }
        }
        event_loop.set_control_flow(ControlFlow::Wait);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(view) = &mut self.view else { return };
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => view.draw(event_loop),
            event => {
                if view.input.on_window_event(&view.window, &event).repaint {
                    view.window.request_redraw();
                }
            }
        }
    }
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
    fn new(event_loop: &ActiveEventLoop, egui: &Context, proxy: &EventLoopProxy<Event>) -> Self {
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
        let mut input = egui_winit::State::new(egui.clone(), ViewportId::ROOT, &window, scale, window.theme(), None);
        input.init_accesskit(event_loop, &window, proxy.clone());

        let (to, from) = mpsc::channel();
        let (chosen, picked) = mpsc::channel();
        let program = std::env::current_exe().map(|own| own.with_file_name("vm.exe")).unwrap_or_default();
        let (owner, wake) = (window.clone(), egui.clone());
        let pick = move |pick: Pick| {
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
                        let dialog =
                            dialog.set_title("選擇映像檔").add_filter("映像檔", &["tar", "tar.gz", "tgz", "gz"]);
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
                    wake.request_repaint();
                }
            });
        };
        let host = Host { program, to, egui: egui.clone() };
        let app = App::new(host, from, Box::new(pick), picked);
        let renderer = EguiSoftwareRender::new(ColorFieldOrder::Bgra).with_caching(false);
        Self { window, surface, input, renderer, app, drawn: None }
    }

    fn draw(&mut self, event_loop: &ActiveEventLoop) {
        let size = self.window.inner_size();
        let (Some(width), Some(height)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else { return };
        let egui = self.input.egui_ctx().clone();
        let out = egui.run_ui(self.input.take_egui_input(&self.window), |ui| self.app.ui(ui));
        self.input.handle_platform_output(&self.window, out.platform_output);
        let commands = out.viewport_output.values().flat_map(|out| &out.commands);
        if commands.into_iter().any(|command| *command == ViewportCommand::Close) {
            event_loop.exit();
        }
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
    }
}
