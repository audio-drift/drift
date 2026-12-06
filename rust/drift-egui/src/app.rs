//! The window, laid out as `src/Main.qml`: the search field, the track
//! playing with its cover, the progress bar and buttons, then either the
//! search results or what's up next. Same single-key shortcuts.

use std::sync::Arc;
use std::time::{Duration, Instant};

use drift_core::{Track, is_link};
use eframe::egui::{
    self, Align, Color32, ColorImage, CornerRadius, FontId, Key, Layout, Margin, RichText, Sense, TextEdit, TextStyle,
    TextureHandle, TextureOptions, Ui, ViewportCommand, vec2,
};

use drift_radio::{Command, Handle, Snapshot};

pub const BACKGROUND: Color32 = Color32::from_rgb(0x0e, 0x0e, 0x10);
const CARD: Color32 = Color32::from_rgb(0x1c, 0x1c, 0x20);
const ERROR: Color32 = Color32::from_rgb(0xff, 0x6b, 0x6b);
/// Omarchy's accent would come from `~/.local/state/omarchy/current`, as `theme.cpp` reads it.
const ACCENT: Color32 = Color32::from_rgb(0x7a, 0xa2, 0xf7);
const RADIUS: u8 = 8;

/// Startup choices from the command line.
#[derive(Default)]
pub struct Options {
    /// Made-up tracks, no network, no mpv; the cover from this JPEG if given.
    pub demo: Option<Option<Arc<drift_radio::Cover>>>,
    /// Hide the window this long after it opens, to measure it hidden.
    pub hide_after: Option<Duration>,
    /// Skip the system fonts that fill in CJK and other scripts.
    pub no_system_fonts: bool,
    /// Play this file or URL in mpv at once.
    pub play: Option<String>,
    /// Draw with OpenGL through eframe rather than on the CPU.
    pub gl: bool,
}

/// Drift's window.
pub struct DriftApp {
    engine: Handle,
    field: String,
    focus_field: bool,
    cover: Option<(String, TextureHandle)>,
    /// The slider's value while it is dragged; the track's position otherwise.
    dragging: Option<f64>,
    help: bool,
    hide_at: Option<Instant>,
    /// Closing hides the window to the tray while a track plays.
    #[cfg(windows)]
    _tray: Option<crate::tray::Tray>,
}

impl DriftApp {
    /// Styles egui like Drift's Material dark theme and starts the engine.
    pub fn new(ctx: &egui::Context, options: Options) -> Self {
        ctx.set_visuals(egui::Visuals::dark());
        ctx.all_styles_mut(|style| {
            style.text_styles = [
                (TextStyle::Small, FontId::proportional(12.0)),
                (TextStyle::Body, FontId::proportional(15.0)),
                (TextStyle::Button, FontId::proportional(15.0)),
                (TextStyle::Heading, FontId::proportional(22.0)),
                (TextStyle::Monospace, FontId::monospace(14.0)),
            ]
            .into();
            style.spacing.button_padding = vec2(14.0, 7.0);
            style.spacing.item_spacing = vec2(12.0, 8.0);
            style.visuals.panel_fill = BACKGROUND;
            style.visuals.window_fill = BACKGROUND;
            style.visuals.extreme_bg_color = CARD;
            style.visuals.selection.bg_fill = ACCENT;
            style.visuals.hyperlink_color = ACCENT;
            for widget in [
                &mut style.visuals.widgets.inactive,
                &mut style.visuals.widgets.hovered,
                &mut style.visuals.widgets.active,
                &mut style.visuals.widgets.noninteractive,
            ] {
                widget.corner_radius = CornerRadius::same(RADIUS);
            }
        });
        let repaint = ctx.clone();
        let engine = Handle::start(Arc::new(move |_| repaint.request_repaint()), options.demo);
        if let Some(url) = options.play {
            engine.send(Command::PlayUrl(url));
        }
        Self {
            #[cfg(windows)]
            _tray: crate::tray::Tray::new(ctx.clone(), engine.sender()),
            engine,
            field: String::new(),
            focus_field: false,
            cover: None,
            dragging: None,
            help: false,
            hide_at: options.hide_after.map(|after| Instant::now() + after),
        }
    }

    fn shortcuts(&mut self, ui: &Ui, typing: bool, view: &Snapshot) {
        let pressed = |key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::L)) {
            self.focus_field = true;
        }
        if pressed(Key::Escape) {
            if self.help {
                self.help = false;
            } else if !view.results.is_empty() {
                self.engine.send(Command::ClearResults);
            }
        }
        if typing {
            return;
        }
        let commands = [
            (Key::Space, Command::TogglePause),
            (Key::N, Command::Next),
            (Key::P, Command::Previous),
            (Key::X, Command::Dislike),
            (Key::ArrowLeft, Command::Seek(-10.0)),
            (Key::ArrowRight, Command::Seek(10.0)),
            (Key::ArrowUp, Command::Volume(5.0)),
            (Key::ArrowDown, Command::Volume(-5.0)),
        ];
        for (key, command) in commands {
            if pressed(key) {
                self.engine.send(command);
            }
        }
        if ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Text(t) if t == "?"))) {
            self.help = !self.help;
        }
        if pressed(Key::Q) {
            ui.ctx().send_viewport_cmd(ViewportCommand::Close);
        }
    }

    fn search_row(&mut self, ui: &mut Ui) -> bool {
        let mut typing = false;
        ui.horizontal(|ui| {
            let label = if is_link(&self.field) { "Start radio" } else { "Search" };
            let button_width = 120.0;
            let field = TextEdit::singleline(&mut self.field)
                .hint_text("Playlist link or song search")
                .desired_width(ui.available_width() - button_width - 12.0)
                .margin(Margin::symmetric(10, 8));
            let response = ui.add(field);
            if std::mem::take(&mut self.focus_field) {
                response.request_focus();
            }
            typing = response.has_focus();
            let enter = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let button = egui::Button::new(RichText::new(label).color(Color32::BLACK)).fill(ACCENT);
            let clicked =
                ui.add_enabled(!self.field.trim().is_empty(), button.min_size(vec2(button_width, 0.0))).clicked();
            if enter || clicked {
                self.engine.send(Command::Submit(self.field.clone()));
            }
        });
        typing
    }

    fn now_playing(&mut self, ui: &mut Ui, view: &Snapshot) {
        ui.horizontal(|ui| {
            let size = vec2(132.0, 132.0);
            let texture = self.cover_texture(ui.ctx(), view);
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            match texture {
                Some(texture) => {
                    egui::Image::new(&texture).corner_radius(CornerRadius::same(RADIUS)).paint_at(ui, rect);
                }
                None => {
                    ui.painter().rect_filled(rect, CornerRadius::same(RADIUS), CARD);
                }
            }
            if response.clicked() {
                self.engine.send(Command::TogglePause);
            }
            ui.add_space(8.0);
            ui.vertical(|ui| {
                ui.set_max_width(ui.available_width());
                if !view.current.id.is_empty() {
                    let from = if view.from_playlist { "From your playlist" } else { "Radio" };
                    ui.label(RichText::new(from).color(ACCENT).size(13.0));
                }
                let title = if view.current.title.is_empty() && view.current.id.is_empty() {
                    "Paste a playlist link or search for a song"
                } else {
                    &view.current.title
                };
                ui.add(egui::Label::new(RichText::new(title).size(22.0).strong()).wrap());
                if !view.current.artist.is_empty() {
                    ui.add(egui::Label::new(RichText::new(&view.current.artist).weak()).truncate());
                }
                if !view.status.is_empty() {
                    ui.add(egui::Label::new(RichText::new(&view.status).weak().size(13.0)).truncate());
                }
            });
        });
    }

    fn cover_texture(&mut self, ctx: &egui::Context, view: &Snapshot) -> Option<TextureHandle> {
        let (id, image) = view.cover.as_ref()?;
        if self.cover.as_ref().is_none_or(|(loaded, _)| loaded != id) {
            let side = image.side as usize;
            let pixels = ColorImage::from_rgba_unmultiplied([side, side], &image.rgba);
            let texture = ctx.load_texture(format!("cover-{id}"), pixels, TextureOptions::LINEAR);
            self.cover = Some((id.clone(), texture));
        }
        self.cover.as_ref().map(|(_, texture)| texture.clone())
    }

    fn progress(&mut self, ui: &mut Ui, view: &Snapshot) {
        ui.horizontal(|ui| {
            let shown = self.dragging.unwrap_or(view.position);
            ui.label(RichText::new(clock(shown)).weak());
            let clock_width = 48.0;
            ui.spacing_mut().slider_width = (ui.available_width() - clock_width).max(40.0);
            let mut value = shown;
            let slider = egui::Slider::new(&mut value, 0.0..=view.duration.max(1.0)).show_value(false);
            let response = ui.add_enabled(view.duration > 0.0, slider);
            if response.dragged() || response.changed() {
                self.dragging = Some(value);
            }
            if (response.drag_stopped() || (response.changed() && !response.dragged())) && self.dragging.is_some() {
                self.engine.send(Command::SeekTo(value));
                self.dragging = None;
            }
            ui.label(RichText::new(clock(view.duration)).weak());
        });
    }

    fn controls(&mut self, ui: &mut Ui, view: &Snapshot) {
        ui.horizontal(|ui| {
            let playing = !view.current.id.is_empty() && !view.paused;
            let label = RichText::new(if playing { "Pause" } else { "Play" }).color(Color32::BLACK);
            if ui.add(egui::Button::new(label).fill(ACCENT).min_size(vec2(120.0, 0.0))).clicked() {
                self.engine.send(Command::TogglePause);
            }
            if ui.add_enabled(!view.current.id.is_empty(), egui::Button::new("Next")).clicked() {
                self.engine.send(Command::Next);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new("? for shortcuts").weak().size(13.0));
                ui.label(RichText::new(format!("Volume {:.0}%", view.volume)).weak());
            });
        });
    }

    fn list(&mut self, ui: &mut Ui, view: &Snapshot) {
        let (heading, tracks, pick) = if view.results.is_empty() {
            ("Up next", &view.upcoming, false)
        } else {
            ("Pick a song to play endless radio like it", &view.results, true)
        };
        ui.label(RichText::new(heading).weak().size(13.0));
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (index, track) in tracks.iter().enumerate() {
                if row(ui, track, pick).clicked() && pick {
                    self.engine.send(Command::PlayResult(index));
                }
            }
        });
    }

    fn help(ui: &mut Ui) {
        let keys = [
            ("Space", "Pause or play"),
            ("N / P", "Next / previous"),
            ("X", "Never play this song again"),
            ("← →", "Back or ahead 10 s"),
            ("↑ ↓", "Volume"),
            ("Ctrl+L", "Search"),
            ("Q", "Quit"),
        ];
        egui::Grid::new("help").num_columns(2).spacing(vec2(24.0, 6.0)).show(ui, |ui| {
            for (key, what) in keys {
                ui.label(RichText::new(key).color(ACCENT));
                ui.label(what);
                ui.end_row();
            }
        });
    }
}

fn row(ui: &mut Ui, track: &Track, pick: bool) -> egui::Response {
    let sense = if pick { Sense::click() } else { Sense::hover() };
    let frame = egui::Frame::new().inner_margin(Margin::symmetric(8, 6)).corner_radius(CornerRadius::same(4));
    let inner = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if track.duration > 0.0 {
                    ui.label(RichText::new(clock(track.duration)).weak());
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(&track.title).truncate());
                    if !track.artist.is_empty() {
                        ui.add(egui::Label::new(RichText::new(&track.artist).weak()).truncate());
                    }
                });
            });
        });
    });
    let response = ui.interact(inner.response.rect, ui.scope_id().with(&track.id), sense);
    if pick && response.hovered() {
        ui.painter().rect_filled(inner.response.rect, CornerRadius::same(4), Color32::from_white_alpha(8));
    }
    response
}

fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0).floor() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

impl DriftApp {
    /// True while the window is hidden in the tray (or by `--hide-after`).
    pub fn hidden(&self) -> bool {
        self.engine.is_hidden()
    }

    /// What runs before each frame, and alone while the window is hidden.
    pub fn tick(&mut self, ctx: &egui::Context) {
        if self.hide_at.is_some_and(|at| Instant::now() >= at) {
            self.hide_at = None;
            self.engine.set_hidden(true);
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        } else if let Some(at) = self.hide_at {
            ctx.request_repaint_after(at.saturating_duration_since(Instant::now()));
        }
        #[cfg(windows)]
        if ctx.input(|i| i.viewport().close_requested()) && !self.engine.snapshot().current.id.is_empty() {
            // Keep playing from the tray, as the C++ app does.
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            self.engine.set_hidden(true);
        }
    }

    /// The frame itself.
    pub fn draw(&mut self, ui: &mut Ui) {
        let view = self.engine.snapshot();
        let panel = egui::Frame::central_panel(ui.style()).fill(BACKGROUND).inner_margin(Margin::same(24));
        egui::CentralPanel::default().frame(panel).show(ui, |ui| {
            let typing = self.search_row(ui);
            self.shortcuts(ui, typing, &view);
            if !view.error.is_empty() {
                ui.add(egui::Label::new(RichText::new(&view.error).color(ERROR)).wrap());
            }
            ui.add_space(8.0);
            self.now_playing(ui, &view);
            ui.add_space(8.0);
            self.progress(ui, &view);
            self.controls(ui, &view);
            ui.add_space(8.0);
            if self.help {
                Self::help(ui);
            } else {
                self.list(ui, &view);
            }
        });
    }
}

impl eframe::App for DriftApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.tick(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
}
