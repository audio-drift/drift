//! The window on the CPU: winit for the window and its events (through
//! egui-winit, as eframe uses it), [`crate::raster`] for the pixels and
//! softbuffer to put them on screen (GDI on Windows, X11 or Wayland shared
//! memory on Linux, a Core Graphics layer on macOS). No GPU, no OpenGL.
//!
//! This is the part of eframe a single window needs: run the app's frame,
//! hand egui's output to the platform, apply its viewport commands, honour
//! `CancelClose`, wake on [`egui::Context::request_repaint`] from other
//! threads, and while hidden run only [`DriftApp::tick`], drawing nothing.

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, ViewportCommand, ViewportEvent, ViewportId, ViewportInfo};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Window, WindowId};

use crate::app::{BACKGROUND, DriftApp, Options};
use crate::raster::Raster;

/// Wakes the event loop from another thread: egui wants a frame within this delay.
struct Repaint(Duration);

struct Live {
    window: Arc<Window>,
    state: egui_winit::State,
    surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    app: DriftApp,
}

struct Runner {
    ctx: egui::Context,
    proxy: EventLoopProxy<Repaint>,
    viewport: egui::ViewportBuilder,
    options: Option<Options>,
    live: Option<Live>,
    raster: Raster,
    info: ViewportInfo,
    actions: Vec<egui_winit::ActionRequested>,
    next_frame: Option<Instant>,
    error: Option<String>,
}

/// Opens the window and runs until it closes.
pub fn run(viewport: egui::ViewportBuilder, options: Options) -> Result<(), String> {
    let event_loop = EventLoop::<Repaint>::with_user_event().build().map_err(|e| e.to_string())?;
    let mut runner = Runner {
        ctx: egui::Context::default(),
        proxy: event_loop.create_proxy(),
        viewport,
        options: Some(options),
        live: None,
        raster: Raster::default(),
        info: ViewportInfo::default(),
        actions: Vec::new(),
        next_frame: None,
        error: None,
    };
    event_loop.run_app(&mut runner).map_err(|e| e.to_string())?;
    runner.error.map_or(Ok(()), Err)
}

impl Runner {
    fn open(&mut self, event_loop: &ActiveEventLoop) -> Result<(), String> {
        let attributes = egui_winit::create_winit_window_attributes(&self.ctx, self.viewport.clone());
        let window = Arc::new(event_loop.create_window(attributes).map_err(|e| e.to_string())?);
        let context = softbuffer::Context::new(Arc::clone(&window)).map_err(|e| e.to_string())?;
        let surface = softbuffer::Surface::new(&context, Arc::clone(&window)).map_err(|e| e.to_string())?;
        let state = egui_winit::State::new(
            self.ctx.clone(),
            ViewportId::ROOT,
            event_loop,
            Some(window.scale_factor() as f32),
            window.theme(),
            None,
        );
        // CJK and other scripts from the system's own fallback, as eframe's system_fonts feature does.
        self.ctx.add_font_provider(Arc::new(egui_system_font_provider::SystemFontProvider::new()));
        let proxy = self.proxy.clone();
        self.ctx.set_request_repaint_callback(move |info| {
            let _ = proxy.send_event(Repaint(info.delay));
        });
        egui_winit::update_viewport_info(&mut self.info, &self.ctx, &window, true);
        let app = DriftApp::new(&self.ctx, self.options.take().unwrap_or_default());
        window.request_redraw();
        self.live = Some(Live { window, state, surface, app });
        Ok(())
    }

    /// Runs a frame and draws it, or only the app's tick while hidden.
    /// Returns false once the window should close.
    fn frame(&mut self) -> bool {
        let Some(live) = self.live.as_mut() else { return true };
        egui_winit::update_viewport_info(&mut self.info, &self.ctx, &live.window, false);
        let mut input = live.state.take_egui_input(&live.window);
        input.viewports = std::iter::once((ViewportId::ROOT, self.info.clone())).collect();
        self.info.events.clear();
        let close_requested = input.viewport().close_requested();

        let (commands, platform_output, repaint_delay, drawn) = if live.app.hidden() {
            let app = &mut live.app;
            let out = self.ctx.run_logic(&input, |ctx| app.tick(ctx));
            let commands = out.viewport_commands.get(&ViewportId::ROOT).cloned().unwrap_or_default();
            (commands, out.platform_output, Duration::MAX, None)
        } else {
            let app = &mut live.app;
            let mut full = self.ctx.run_ui(input, |ui| {
                app.tick(ui.ctx());
                app.draw(ui);
            });
            let (commands, delay) = full
                .viewport_output
                .remove(&ViewportId::ROOT)
                .map_or((Vec::new(), Duration::MAX), |v| (v.commands, v.repaint_delay));
            let primitives = self.ctx.tessellate(std::mem::take(&mut full.shapes), full.pixels_per_point);
            let drawn = (primitives, full.pixels_per_point, full.textures_delta);
            (commands, full.platform_output, delay, Some(drawn))
        };

        live.state.handle_platform_output(&live.window, platform_output);
        if let Some((primitives, ppp, mut textures)) = drawn {
            self.raster.set_textures(&mut textures);
            draw(&mut live.surface, &live.window, &self.raster, &primitives, ppp);
            self.raster.free_textures(&mut textures);
        }
        let cancelled = commands.contains(&ViewportCommand::CancelClose);
        egui_winit::process_viewport_commands(&self.ctx, &mut self.info, commands, &live.window, &mut self.actions);
        self.actions.clear();
        if close_requested && !cancelled {
            return false;
        }
        self.next_frame = (repaint_delay < Duration::from_secs(3600)).then(|| Instant::now() + repaint_delay);
        true
    }
}

fn draw(
    surface: &mut softbuffer::Surface<Arc<Window>, Arc<Window>>,
    window: &Window,
    raster: &Raster,
    primitives: &[egui::ClippedPrimitive],
    ppp: f32,
) {
    let size = window.inner_size();
    let (Some(width), Some(height)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else { return };
    if surface.resize(width, height).is_err() {
        return;
    }
    let Ok(mut buffer) = surface.buffer_mut() else { return };
    raster.paint(primitives, ppp, &mut buffer, width.get() as usize, BACKGROUND);
    let _ = buffer.present();
}

impl ApplicationHandler<Repaint> for Runner {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.live.is_none()
            && let Err(e) = self.open(event_loop)
        {
            self.error = Some(e);
            event_loop.exit();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(live) = self.live.as_mut() else { return };
        match &event {
            WindowEvent::RedrawRequested => {
                if !self.frame() {
                    self.live = None;
                    event_loop.exit();
                }
                return;
            }
            WindowEvent::CloseRequested => self.info.events.push(ViewportEvent::Close),
            _ => {}
        }
        let response = live.state.on_window_event(&live.window, &event);
        if response.repaint {
            live.window.request_redraw();
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, Repaint(delay): Repaint) {
        let at = Instant::now() + delay;
        self.next_frame = Some(self.next_frame.map_or(at, |next| next.min(at)));
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        match self.next_frame {
            Some(at) if at <= Instant::now() => {
                self.next_frame = None;
                let Some(live) = self.live.as_ref() else { return };
                if live.app.hidden() {
                    // A hidden window gets no redraw events on Windows: tick here instead.
                    if !self.frame() {
                        self.live = None;
                        event_loop.exit();
                    }
                } else {
                    live.window.request_redraw();
                }
                event_loop.set_control_flow(ControlFlow::Wait);
            }
            Some(at) => event_loop.set_control_flow(ControlFlow::WaitUntil(at)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}
