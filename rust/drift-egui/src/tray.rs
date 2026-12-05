//! The tray icon on Windows, as the C++ app's QSystemTrayIcon: a click
//! brings back the hidden window; the menu pauses, skips and quits.

use eframe::egui::{Context, ViewportCommand};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::engine::{Command, CommandSender};

/// Keeps the icon in the tray while it lives.
pub struct Tray {
    _icon: TrayIcon,
}

impl Tray {
    /// Adds the icon. Its events arrive on the window's thread, from the
    /// same Windows message loop, and reach eframe's `logic` even while the
    /// window is hidden.
    pub fn new(ctx: Context, engine: CommandSender) -> Option<Self> {
        let menu = Menu::new();
        let show = MenuItem::new("Show Drift", true, None);
        let pause = MenuItem::new("Pause or play", true, None);
        let next = MenuItem::new("Next", true, None);
        let quit = MenuItem::new("Quit", true, None);
        menu.append_items(&[&show, &pause, &next, &quit]).ok()?;
        let icon = TrayIconBuilder::new()
            .with_tooltip("Drift")
            .with_icon(dot())
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .ok()?;

        let reveal = {
            let ctx = ctx.clone();
            let engine = engine.clone();
            move || {
                engine.set_hidden(false);
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
                ctx.request_repaint();
            }
        };
        let on_click = reveal.clone();
        TrayIconEvent::set_event_handler(Some(move |event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                on_click();
            }
        }));
        let ids = (show.id().clone(), pause.id().clone(), next.id().clone(), quit.id().clone());
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
            if event.id == ids.0 {
                reveal();
            } else if event.id == ids.1 {
                engine.send(Command::TogglePause);
            } else if event.id == ids.2 {
                engine.send(Command::Next);
            } else if event.id == ids.3 {
                engine.stop();
                std::process::exit(0);
            }
        })));
        Some(Self { _icon: icon })
    }
}

/// A round accent-coloured icon, drawn here so the prototype needs no resource.
fn dot() -> Icon {
    const SIZE: u32 = 32;
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (dx, dy) = (x as f32 - 15.5, y as f32 - 15.5);
            let alpha = ((15.0 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0) * 255.0) as u8;
            rgba.extend_from_slice(&[0x7a, 0xa2, 0xf7, alpha]);
        }
    }
    Icon::from_rgba(rgba, SIZE, SIZE).expect("a 32×32 RGBA icon")
}
