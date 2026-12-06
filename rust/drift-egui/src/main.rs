//! A prototype of Drift's window in egui, on drift-core, to see what it
//! costs in memory against the Qt one. `--demo [cover.jpg]` fills it with
//! made-up tracks and plays nothing; `--hide-after <seconds>` hides it;
//! `--play <file or URL>` plays one thing in mpv, outside the radio.
//!
//! It draws on the CPU ([`soft`], [`raster`]) unless `--gl` asks for
//! eframe's OpenGL renderer.
#![forbid(unsafe_code)]
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod engine;
mod mpv;
mod net;
mod raster;
mod soft;
mod tools;
#[cfg(windows)]
mod tray;

use std::time::Duration;

fn options() -> Result<app::Options, String> {
    let mut options = app::Options::default();
    let mut args = std::env::args().skip(1).peekable();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--demo" => {
                let cover = args.next_if(|a| !a.starts_with("--"));
                let image = match cover {
                    Some(path) => {
                        let bytes = std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
                        Some(net::decode_cover(&bytes).ok_or_else(|| format!("{path}: not a JPEG"))?)
                    }
                    None => None,
                };
                options.demo = Some(image);
            }
            "--hide-after" => {
                let seconds = args.next().and_then(|s| s.parse::<f64>().ok()).ok_or("--hide-after <seconds>")?;
                options.hide_after = Some(Duration::from_secs_f64(seconds));
            }
            "--play" => options.play = Some(args.next().ok_or("--play <file or URL>")?),
            "--gl" => options.gl = true,
            "--no-system-fonts" => options.no_system_fonts = true,
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(options)
}

fn main() {
    let options = options().unwrap_or_else(|e| {
        eprintln!("drift-egui: {e}");
        std::process::exit(2);
    });
    let viewport = eframe::egui::ViewportBuilder::default()
        .with_title("Drift")
        .with_app_id("drift-egui")
        .with_inner_size([720.0, 560.0])
        .with_min_inner_size([520.0, 500.0]);
    let result = if options.gl {
        let native = eframe::NativeOptions {
            viewport,
            system_font_fallback: !options.no_system_fonts,
            ..eframe::NativeOptions::default()
        };
        eframe::run_native("Drift", native, Box::new(|cc| Ok(Box::new(app::DriftApp::new(&cc.egui_ctx, options)))))
            .map_err(|e| e.to_string())
    } else {
        soft::run(viewport, options)
    };
    if let Err(e) = result {
        eprintln!("drift-egui: {e}");
        std::process::exit(1);
    }
}
