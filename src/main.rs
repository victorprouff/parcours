#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod exercise;
mod fit;
mod history;
mod model;
mod storage;
mod update;
mod watch;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Parcours – entraînements Garmin")
            .with_inner_size([1180.0, 700.0])
            .with_app_id("parcours")
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default()),
        ..Default::default()
    };
    eframe::run_native("parcours", options, Box::new(|cc| Ok(Box::new(app::ParcoursApp::new(&cc.egui_ctx)))))
}
