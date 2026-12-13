//! The tray icon on Windows, as the C++ app's QSystemTrayIcon: a closed
//! window keeps the music going, so the tray is the way back to it, or out.
//! A click shows the window; the menu shows it, pauses, skips, installs an
//! update, reports a bug and quits, in the window's language.

use std::cell::Cell;
use std::rc::Rc;

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::app::{App, post};

/// The icon `build.rs` puts in drift.exe.
pub const ICON: u16 = 1;

/// Adds the icon. Its events come from the Windows message loop that winit
/// runs for Slint, on Slint's thread.
pub fn start(app: &Rc<App>) {
    let menu = Menu::new();
    let show = MenuItem::new("", true, None);
    let pause = MenuItem::new("", true, None);
    let next = MenuItem::new("", true, None);
    let update = MenuItem::new("", true, None);
    let report = MenuItem::new("", true, None);
    let quit = MenuItem::new("", true, None);
    if menu.append_items(&[&show, &pause, &next, &PredefinedMenuItem::separator(), &report, &quit]).is_err() {
        return;
    }
    let icon = Icon::from_resource(ICON, None).ok();
    let mut builder =
        TrayIconBuilder::new().with_tooltip("Drift").with_menu(Box::new(menu.clone())).with_menu_on_left_click(false);
    if let Some(icon) = icon {
        builder = builder.with_icon(icon);
    }
    let Ok(tray): Result<TrayIcon, _> = builder.build() else { return };

    TrayIconEvent::set_event_handler(Some(|event| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
            post(|app| app.show());
        }
    }));
    let ids = [
        show.id().clone(),
        pause.id().clone(),
        next.id().clone(),
        update.id().clone(),
        report.id().clone(),
        quit.id().clone(),
    ];
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
        let Some(item) = ids.iter().position(|id| *id == event.id) else { return };
        post(move |app| match item {
            0 => app.show(),
            1 => app.engine.send(drift_radio::Command::TogglePause),
            2 => app.engine.send(drift_radio::Command::Next),
            3 => app.install_update(),
            4 => app.report_bug(),
            _ => {
                let _ = slint::quit_event_loop();
            }
        });
    })));

    // The update item is in the menu only while there is one.
    let updating = Cell::new(false);
    // Snapshots come every second while a track plays; the menu changes far less often.
    let last = std::cell::RefCell::new(None);
    app.follow(Box::new(move |app, view| {
        let has_track = !view.current.id.is_empty();
        let offer = app.offer();
        let state = (view.current.id.clone(), view.playing, offer.clone(), app.i18n.language());
        if last.borrow().as_ref() == Some(&state) {
            return;
        }
        *last.borrow_mut() = Some(state);
        show.set_text(app.i18n.tr("Show Drift"));
        pause.set_text(app.i18n.tr(if view.playing { "Pause" } else { "Play" }));
        next.set_text(app.i18n.tr("Next"));
        update.set_text(app.i18n.tr(if offer.ready { "Restart and update" } else { "Download the update" }));
        report.set_text(app.i18n.tr("Report a bug"));
        quit.set_text(app.i18n.tr("Quit"));
        pause.set_enabled(has_track);
        next.set_enabled(has_track);
        let offered = !offer.version.is_empty();
        if offered != updating.replace(offered) {
            if offered {
                let _ = menu.insert(&update, 3);
            } else {
                let _ = menu.remove(&update);
            }
        }
        let tip =
            if has_track { format!("{} — {}", view.current.title, view.current.artist) } else { "Drift".to_owned() };
        let _ = tray.set_tooltip(Some(tip));
    }));
}
