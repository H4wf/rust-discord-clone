//! Binary entry point: launch the egui/eframe desktop client.

use discord_client::App;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([900.0, 600.0])
            .with_title("Discord Clone"),
        ..Default::default()
    };

    eframe::run_native(
        "Discord Clone",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}
