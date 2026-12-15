//! An app's windows on the desktop: each a window of winit, drawn by wgpu
//! (through egui-wgpu), its egui fed by egui-winit, an [`App`] of its own
//! shown in it. No window is above the others: one closed goes alone, and
//! the program ends with the last one. An app asked for that a window open
//! stands for is taken by it, that window raised (see [`App::take`]).
//!
//! Each window has its own egui context, renderer and app; they share the
//! device of the GPU. A window is drawn when something happens in it, and
//! when egui asks for it again (an animation, `request_repaint_after`).
//!
//! When `CASEMENT_CONTROL` names a path, the windows are driven from there
//! too (see [`crate::control`]).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use egui::{ClippedPrimitive, ViewportBuilder, ViewportId, ViewportInfo};
use egui_wgpu::wgpu;
use egui_wgpu::{Renderer, RendererOptions, ScreenDescriptor, WgpuConfiguration, WgpuSetup};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::WindowId;

use crate::control::{self, Command, Reply, Request};
use crate::drive::Step;
use crate::raise;
use crate::scene::Scene;
use crate::text::Text;
use crate::theme::palette;

/// What a window shows: an app of its own, drawn a frame at a time.
pub trait App: Sized {
    /// The window's title as it opens (to change it later, send
    /// `egui::ViewportCommand::Title`).
    fn title(&self) -> String;

    /// A frame of the window: everything it shows, drawn in `ui` (the
    /// whole window).
    fn frame(&mut self, ui: &mut egui::Ui);

    /// Apps to open in windows of their own, asked after each frame. Each
    /// is offered first to the windows open, the one focused last first
    /// (see [`App::take`]): one that takes it is raised in its place, and
    /// this one told (see [`App::taken`]).
    fn opened(&mut self) -> Vec<Self> {
        vec![]
    }

    /// An app asked for (see [`App::opened`]) that this window stands for,
    /// such as one on the document it shows: taken, this window does what
    /// that one would have (goes where it was to open, say), and is raised
    /// over the others in its place; no window opens. Given back when this
    /// window does not stand for it, as by default.
    fn take(&mut self, app: Self) -> Result<(), Self> {
        Err(app)
    }

    /// An app this window asked for (see [`App::opened`]) was taken by
    /// another window, `by`, raised in its place (see [`App::take`]).
    fn taken(&mut self, _by: &Self) {}

    /// Whether the window closes, asked after each frame.
    fn closed(&self) -> bool {
        false
    }

    /// A window this one asked for (see [`App::opened`]) could not open: why.
    fn failed(&mut self, _error: String) {}
}

/// How an app's windows open.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// The name the desktop knows the app by (its `.desktop` entry's), so it
    /// shows its icon and groups its windows.
    pub app_id: String,
    /// The size of the first window, in points, and of the others.
    pub first_size: [f32; 2],
    pub other_size: [f32; 2],
}

impl Default for Options {
    fn default() -> Options {
        Options { app_id: "casement".into(), first_size: [900.0, 760.0], other_size: [820.0, 600.0] }
    }
}

/// Opens a window on `first`, and runs the program until its last window
/// is closed.
pub fn run<A: App>(first: A, options: Options) -> Result<(), String> {
    let event_loop = EventLoop::<Request>::with_user_event().build().map_err(|e| format!("cannot open the window: {e}"))?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let socket = std::env::var_os(control::ENV).filter(|p| !p.is_empty()).map(PathBuf::from);
    if let Some(path) = &socket {
        let proxy = event_loop.create_proxy();
        control::listen(path, move |r| proxy.send_event(r).is_ok())?;
        eprintln!("casement: driven from {} (casement-ctl --socket {} help)", path.display(), path.display());
    }
    let mut program = Program { gpu: None, shells: vec![], first: Some(first), options, failed: None, clock: 0, wayland: None };
    let ran = event_loop.run_app(&mut program).map_err(|e| e.to_string());
    if let Some(path) = &socket {
        let _ = std::fs::remove_file(path);
    }
    ran?;
    program.failed.map_or(Ok(()), Err)
}

/// Runs an app of one window, titled `title`, that draws what `ui` draws in
/// it (on the content's background), with the text of a window.
pub fn run_ui(title: &str, ui: impl FnMut(&mut egui::Ui, &mut Text)) -> Result<(), String> {
    run(Single { title: title.to_string(), text: Text::system()?, ui }, Options::default())
}

/// An app of one window drawn by a closure (see [`run_ui`]).
struct Single<F> {
    title: String,
    text: Text,
    ui: F,
}

impl<F: FnMut(&mut egui::Ui, &mut Text)> App for Single<F> {
    fn title(&self) -> String {
        self.title.clone()
    }

    fn frame(&mut self, ui: &mut egui::Ui) {
        let frame = egui::Frame::central_panel(ui.style()).fill(palette::BACKGROUND);
        egui::CentralPanel::default().frame(frame).show(ui, |ui| (self.ui)(ui, &mut self.text));
        self.text.end_frame(ui.ctx());
    }
}

/// What the program draws with: the GPU, found for the first window.
struct Gpu {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
}

/// A command driving a window, being done frame by frame.
#[derive(Default)]
struct Script {
    steps: VecDeque<Step>,
    /// When the wait of the step in front of the others ends.
    wait_until: Option<Instant>,
    /// Where its answer goes, once the window settles.
    reply: Option<mpsc::Sender<Reply>>,
    /// Frames drawn since its last step, while the window asks for more at once.
    settling: u32,
}

/// The most frames a window is drawn after a command, while it asks for
/// more at once, before the command is answered anyway.
const MAX_SETTLING: u32 = 30;

/// A window of the desktop and what it shows.
struct Shell<A> {
    window: Arc<winit::window::Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer,
    ctx: egui::Context,
    input: egui_winit::State,
    info: ViewportInfo,
    app: A,
    /// When egui asked to be drawn again.
    repaint_at: Option<Instant>,
    /// What the last frame drew, at how many pixels per point (for screenshots).
    last: Option<(Vec<ClippedPrimitive>, f32)>,
    script: Script,
    /// It has the keyboard's focus; when it last got it (see `Program::clock`).
    focused: bool,
    focused_at: u64,
}

/// The program: its windows, and the app the first one opens on.
struct Program<A> {
    gpu: Option<Gpu>,
    shells: Vec<Shell<A>>,
    first: Option<A>,
    options: Options,
    /// Why the first window could not open.
    failed: Option<String>,
    /// How many times a window got the focus: when each got it last.
    clock: u64,
    /// Raising windows on Wayland, once one was (see `raise`).
    wayland: Option<Result<raise::Wayland, String>>,
}

impl<A: App> Program<A> {
    /// Opens a window on an app; the first one also finds the GPU.
    fn open(&mut self, event_loop: &ActiveEventLoop, app: A) -> Result<(), String> {
        let ctx = egui::Context::default();
        crate::setup(&ctx);
        let size = if self.gpu.is_none() { self.options.first_size } else { self.options.other_size };
        let builder = ViewportBuilder::default().with_title(app.title()).with_inner_size(size).with_app_id(self.options.app_id.clone());
        let window = Arc::new(egui_winit::create_window(&ctx, event_loop, &builder).map_err(|e| e.to_string())?);
        let gpu = match self.gpu.take() {
            Some(gpu) => gpu,
            None => Gpu::new(event_loop, &window)?,
        };
        let shell = Shell::new(&gpu, window, ctx, event_loop, app);
        self.gpu = Some(gpu);
        let shell = shell?;
        shell.window.request_redraw();
        self.shells.push(shell);
        Ok(())
    }

    /// Shows an app window `asker` asked for (see `App::opened`): in the
    /// window open that takes it, the one focused last first, raised over
    /// the others; or else in a window of its own.
    fn place(&mut self, event_loop: &ActiveEventLoop, asker: WindowId, mut app: A) {
        let mut order: Vec<usize> = (0..self.shells.len()).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(self.shells[i].focused_at));
        for i in order {
            match self.shells[i].app.take(app) {
                Ok(()) => return self.raise(asker, i),
                Err(back) => app = back,
            }
        }
        if let Err(e) = self.open(event_loop, app)
            && let Some(s) = self.shells.iter_mut().find(|s| s.window.id() == asker)
        {
            s.app.failed(e);
        }
    }

    /// Raises window `i`, which took an app window `asker` asked for, over
    /// the others (when it is not that one), and tells `asker`.
    fn raise(&mut self, asker: WindowId, i: usize) {
        self.shells[i].window.request_redraw();
        let Some(a) = self.shells.iter().position(|s| s.window.id() == asker) else { return };
        if a == i {
            return;
        }
        let (from, to) = (self.shells[a].window.clone(), self.shells[i].window.clone());
        if let Err(e) = raise::raise(&mut self.wayland, &from, &to) {
            eprintln!("casement: cannot raise the window \"{}\": {e}", self.shells[i].app.title());
        }
        let (asking, taking) = if a < i {
            let (left, right) = self.shells.split_at_mut(i);
            (&mut left[a], &right[0])
        } else {
            let (left, right) = self.shells.split_at_mut(a);
            (&mut right[0], &left[i])
        };
        asking.app.taken(&taking.app);
        asking.window.request_redraw();
    }

    /// Does a command asked of window `i`; an action is answered once it is
    /// done (see `Shell::paint`).
    fn command(&mut self, event_loop: &ActiveEventLoop, i: usize, command: Command, reply: mpsc::Sender<Reply>) {
        let n = self.shells.len();
        let answer = |r: Reply| {
            let _ = reply.send(r);
        };
        if let Command::Windows = command {
            let lines: Vec<String> = self.shells.iter().enumerate().map(|(k, s)| s.header(k)).collect();
            return answer(Ok(lines.join("\n")));
        }
        let Some(shell) = self.shells.get_mut(i) else {
            return answer(Err(format!("no window {i}: {n} open (see windows)")));
        };
        match command {
            Command::Help => answer(Ok(control::HELP.to_string())),
            Command::Windows => {}
            Command::Window(_) => answer(Ok(shell.header(i))),
            Command::Snapshot => answer(Ok(format!("{}\n{}", shell.header(i), Scene::of(&shell.ctx).dump()))),
            Command::Screenshot(path) => match self.gpu.as_ref() {
                Some(gpu) => answer(shell.screenshot(gpu, &path)),
                None => answer(Err("no GPU yet".into())),
            },
            Command::Act(action) if shell.script.reply.is_none() => match action.steps(&Scene::of(&shell.ctx)) {
                Ok(steps) => {
                    shell.script = Script { steps: steps.into(), reply: Some(reply), ..Script::default() };
                    shell.window.request_redraw();
                }
                Err(e) => answer(Err(e)),
            },
            Command::Act(_) => answer(Err(format!("window {i} is still doing another command"))),
            Command::Close => {
                answer(Ok(String::new()));
                self.shells.remove(i);
            }
            Command::Quit => {
                answer(Ok(String::new()));
                self.shells.clear();
            }
        }
        if self.shells.is_empty() {
            event_loop.exit();
        }
    }
}

impl Gpu {
    /// The GPU that draws in `window` (and in the others, then).
    fn new(event_loop: &ActiveEventLoop, window: &Arc<winit::window::Window>) -> Result<Gpu, String> {
        let mut config = WgpuConfiguration::default();
        if let WgpuSetup::CreateNew(create) = &mut config.wgpu_setup {
            create.display_handle = Some(Box::new(event_loop.owned_display_handle()));
        }
        let instance = pollster::block_on(config.wgpu_setup.new_instance());
        let surface = instance.create_surface(window.clone()).map_err(|e| e.to_string())?;
        let state = pollster::block_on(egui_wgpu::RenderState::create(&config, &instance, Some(&surface), RendererOptions::default()))
            .map_err(|e| format!("no GPU to draw with: {e}"))?;
        Ok(Gpu { instance, adapter: state.adapter, device: state.device, queue: state.queue })
    }
}

impl<A: App> Shell<A> {
    fn new(gpu: &Gpu, window: Arc<winit::window::Window>, ctx: egui::Context, event_loop: &ActiveEventLoop, app: A) -> Result<Shell<A>, String> {
        let surface = gpu.instance.create_surface(window.clone()).map_err(|e| e.to_string())?;
        let format = egui_wgpu::preferred_framebuffer_format(&surface.get_capabilities(&gpu.adapter).formats).map_err(|e| e.to_string())?;
        let size = window.inner_size();
        let mut config = surface.get_default_config(&gpu.adapter, size.width.max(1), size.height.max(1)).ok_or("the window cannot be drawn in")?;
        config.format = format;
        config.view_formats = vec![format];
        config.present_mode = wgpu::PresentMode::AutoVsync;
        surface.configure(&gpu.device, &config);
        let renderer = Renderer::new(&gpu.device, format, RendererOptions::default());
        let max_texture = gpu.device.limits().max_texture_dimension_2d as usize;
        let input = egui_winit::State::new(ctx.clone(), ViewportId::ROOT, event_loop, Some(window.scale_factor() as f32), None, Some(max_texture));
        let mut info = ViewportInfo::default();
        egui_winit::update_viewport_info(&mut info, &ctx, &window, true);
        Ok(Shell { window, surface, config, renderer, ctx, input, info, app, repaint_at: None, last: None, script: Script::default(), focused: false, focused_at: 0 })
    }

    /// Its line in the list of windows: `window 0 "Title" 900x760 points`,
    /// and `[focused]` when it has the keyboard's focus.
    fn header(&self, i: usize) -> String {
        let size = self.ctx.content_rect().size();
        let focused = if self.focused { " [focused]" } else { "" };
        format!("window {i} \"{}\" {}x{} points{focused}", self.app.title(), size.x.round(), size.y.round())
    }

    /// The window was resized: its surface follows.
    fn resize(&mut self, gpu: &Gpu, width: u32, height: u32) {
        if width > 0 && height > 0 {
            (self.config.width, self.config.height) = (width, height);
            self.surface.configure(&gpu.device, &self.config);
        }
    }

    /// A frame of the window: its app shown, then drawn, with the input of
    /// the next step of the command driving it (if any). Returns the apps
    /// to open in windows of their own.
    fn paint(&mut self, gpu: &Gpu) -> Vec<A> {
        let mut raw = self.input.take_egui_input(&self.window);
        egui_winit::update_viewport_info(&mut self.info, &self.ctx, &self.window, false);
        raw.viewports = std::iter::once((ViewportId::ROOT, self.info.clone())).collect();
        let stepped = self.script_step(&mut raw);
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(raw, |ui| app.frame(ui));
        self.input.handle_platform_output(&self.window, std::mem::take(&mut out.platform_output));
        self.repaint_at = None;
        let mut again_at_once = false;
        if let Some(viewport) = out.viewport_output.remove(&ViewportId::ROOT) {
            let mut actions = vec![];
            egui_winit::process_viewport_commands(&self.ctx, &mut self.info, viewport.commands, &self.window, &mut actions);
            // Pasting (asked by a menu): what the clipboard has comes as typed.
            if actions.iter().any(|a| matches!(a, egui_winit::ActionRequested::Paste))
                && let Some(text) = self.input.clipboard_text().filter(|t| !t.is_empty())
            {
                self.input.egui_input_mut().events.push(egui::Event::Paste(text.replace("\r\n", "\n")));
                self.window.request_redraw();
            }
            again_at_once = viewport.repaint_delay.is_zero();
            if viewport.repaint_delay < Duration::MAX {
                self.repaint_at = Instant::now().checked_add(viewport.repaint_delay);
            }
        }
        let primitives = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        self.draw(gpu, &primitives, std::mem::take(&mut out.textures_delta), out.pixels_per_point);
        self.last = Some((primitives, out.pixels_per_point));
        self.script_frame_done(stepped, again_at_once);
        self.app.opened()
    }

    /// Gives `raw` the input of the next step of the command driving the
    /// window, if its time came: whether it did.
    fn script_step(&mut self, raw: &mut egui::RawInput) -> bool {
        let s = &mut self.script;
        let Some(step) = s.steps.front() else { return false };
        if !step.delay.is_zero() {
            let until = *s.wait_until.get_or_insert_with(|| Instant::now() + step.delay);
            if Instant::now() < until {
                return false;
            }
            s.wait_until = None;
        }
        let step = s.steps.pop_front().unwrap_or_default();
        raw.events.extend(step.events);
        s.settling = 0;
        true
    }

    /// After a frame: the next step drawn at once (or when its wait ends);
    /// the command answered once the window settled.
    fn script_frame_done(&mut self, stepped: bool, again_at_once: bool) {
        let s = &mut self.script;
        if let Some(until) = s.wait_until {
            self.repaint_at = Some(self.repaint_at.map_or(until, |r| r.min(until)));
        } else if !s.steps.is_empty() {
            self.window.request_redraw();
        } else if s.reply.is_some() {
            if !stepped {
                s.settling += 1;
            }
            if again_at_once && s.settling < MAX_SETTLING {
                self.window.request_redraw();
            } else if let Some(reply) = s.reply.take() {
                let _ = reply.send(Ok(String::new()));
            }
        }
    }

    /// Writes a PNG of what the last frame drew.
    fn screenshot(&mut self, gpu: &Gpu, path: &Path) -> Reply {
        let (primitives, ppp) = self.last.as_ref().ok_or("the window has not been drawn yet")?;
        let size = [self.config.width, self.config.height];
        let image = crate::capture::render(&gpu.device, &gpu.queue, &mut self.renderer, self.config.format, size, *ppp, primitives, palette::CHROME)?;
        image.save(path).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        Ok(format!("wrote {} ({}x{} pixels, {ppp} pixels per point)", path.display(), size[0], size[1]))
    }

    /// Draws what egui laid out on the window's surface.
    /// The textures egui made are made here first, whether it is drawn or
    /// not, and those it freed are freed once it is.
    fn draw(&mut self, gpu: &Gpu, primitives: &[ClippedPrimitive], mut textures: egui::TexturesDelta, pixels_per_point: f32) {
        for (id, deltas) in &textures.set {
            for delta in deltas {
                self.renderer.update_texture(&gpu.device, &gpu.queue, *id, delta);
            }
        }
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => Some(frame),
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                self.surface.configure(&gpu.device, &self.config);
                Some(frame)
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&gpu.device, &self.config);
                self.window.request_redraw();
                None
            }
            // Hidden, or late: drawn next time.
            _ => None,
        };
        if let Some(frame) = frame {
            let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
            let screen = ScreenDescriptor { size_in_pixels: [self.config.width, self.config.height], pixels_per_point };
            let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("window") });
            let commands = self.renderer.update_buffers(&gpu.device, &gpu.queue, &mut encoder, primitives, &screen);
            let [r, g, b, a] = palette::CHROME.to_normalized_gamma_f32();
            {
                let mut pass = encoder
                    .begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("window"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &view,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color { r: r as f64, g: g as f64, b: b as f64, a: a as f64 }),
                                store: wgpu::StoreOp::Store,
                            },
                            depth_slice: None,
                        })],
                        ..Default::default()
                    })
                    .forget_lifetime();
                self.renderer.render(&mut pass, primitives, &screen);
            }
            gpu.queue.submit(commands.into_iter().chain([encoder.finish()]));
            self.window.pre_present_notify();
            gpu.queue.present(frame);
        }
        for id in &textures.free {
            self.renderer.free_texture(id);
        }
        textures.clear();
    }
}

impl<A: App> ApplicationHandler<Request> for Program<A> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(app) = self.first.take()
            && let Err(e) = self.open(event_loop, app)
        {
            self.failed = Some(e);
            event_loop.exit();
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, request: Request) {
        self.command(event_loop, request.window, request.command, request.reply);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(i) = self.shells.iter().position(|s| s.window.id() == id) else { return };
        let Some(gpu) = self.gpu.as_ref() else { return };
        let shell = &mut self.shells[i];
        let response = shell.input.on_window_event(&shell.window, &event);
        let mut opened = vec![];
        match event {
            // Closed, its app goes.
            WindowEvent::CloseRequested | WindowEvent::Destroyed => {
                self.shells.remove(i);
            }
            WindowEvent::Resized(size) => {
                shell.resize(gpu, size.width, size.height);
                shell.window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                opened = shell.paint(gpu);
                if shell.app.closed() {
                    self.shells.remove(i);
                }
            }
            WindowEvent::Focused(focused) => {
                shell.focused = focused;
                if focused {
                    self.clock += 1;
                    shell.focused_at = self.clock;
                }
                if response.repaint {
                    shell.window.request_redraw();
                }
            }
            _ => {
                if response.repaint {
                    shell.window.request_redraw();
                }
            }
        }
        for app in opened {
            self.place(event_loop, id, app);
        }
        if self.shells.is_empty() {
            event_loop.exit();
        }
    }

    /// Draws again the windows whose time came, and waits for the next.
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let mut next = None::<Instant>;
        for s in &mut self.shells {
            match s.repaint_at {
                Some(at) if at <= now => {
                    s.repaint_at = None;
                    s.window.request_redraw();
                }
                Some(at) => next = Some(next.map_or(at, |n| n.min(at))),
                None => {}
            }
        }
        event_loop.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}
