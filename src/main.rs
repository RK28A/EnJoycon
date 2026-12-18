#![cfg_attr(
    all(windows, not(debug_assertions), not(test)),
    windows_subsystem = "windows"
)]
#![cfg_attr(not(windows), allow(dead_code))]

mod app;
mod config;
mod filter;
mod gauge;
mod hide;
mod hub;
mod platform;
mod setup;
mod sim;
mod theme;
mod vpad;
mod widgets;
#[cfg(windows)]
mod xinput;

#[cfg(all(test, windows))]
mod bench_tests;
#[cfg(test)]
mod filter_tests;

use eframe::egui;

const ICON_SIZE: u32 = 64;

fn main() {
    if std::env::args().any(|a| a == platform::PROBE_FLAG) {
        platform::answer_probe();
    }
    std::panic::set_hook(Box::new(|info| {
        platform::alert(&format!("EnJoycon a rencontré une erreur.\n\n{info}"), true);
        std::process::exit(1);
    }));
    if !platform::first_instance() {
        platform::alert("EnJoycon est déjà ouvert.", false);
        return;
    }

    let hub = hub::Hub::start(config::Config::load(), platform::scanner());
    if std::env::args().any(|a| a == "--demo") {
        hub.set_demo(true);
    }

    let icon = egui::IconData {
        rgba: include_bytes!("../assets/icon.rgba").to_vec(),
        width: ICON_SIZE,
        height: ICON_SIZE,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("EnJoycon")
            .with_inner_size([1120.0, 640.0])
            .with_min_inner_size([952.0, 544.0])
            .with_icon(icon),
        centered: true,
        ..Default::default()
    };
    let panel = hub.clone();
    let result = eframe::run_native(
        "EnJoycon",
        options,
        Box::new(move |cc| Ok(Box::new(app::EnJoyconApp::new(cc, panel)))),
    );
    hub.shutdown();
    if let Err(error) = result {
        platform::alert(&format!("Impossible d'ouvrir la fenêtre.\n\n{error}"), true);
    }
}
