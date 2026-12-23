#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use editor::app::{App, Settings};

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default().with_inner_size([1440.0, 900.0]).with_title("Editor"),
        ..Default::default()
    };
    let folder = std::env::args().nth(1).map(Into::into);
    eframe::run_native("editor", options, Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx, folder, Settings::load(), true)))))
}
