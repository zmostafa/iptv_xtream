mod api;
mod app;
mod db;
mod downloads;
mod models;
mod player;
mod search;
mod sync;

use app::images::PosterLoader;
use app::state::CACHE_DIR;
use app::IPTVApp;
use std::sync::Arc;

fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "noto_arabic".to_owned(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/NotoSansArabic-Regular.ttf"
        ))),
    );
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .push("noto_arabic".to_owned());
    }
    ctx.set_fonts(fonts);
}

#[tokio::main(flavor = "multi_thread")]
async fn main() -> eframe::Result {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let options = eframe::NativeOptions {
        // The embedded player draws through OpenGL.
        renderer: eframe::Renderer::Glow,
        viewport: egui::ViewportBuilder::default()
            .with_title("IPTV Xtream")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([720.0, 480.0]),
        ..Default::default()
    };

    let runtime = tokio::runtime::Handle::current();
    eframe::run_native(
        "IPTV Xtream",
        options,
        Box::new(move |cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            let _ = std::fs::create_dir_all(CACHE_DIR);
            cc.egui_ctx.add_image_loader(Arc::new(PosterLoader::new(
                db::ImageCache::new(&format!("{CACHE_DIR}/image_cache")),
                api::http_client(),
                runtime,
            )));
            setup_fonts(&cc.egui_ctx);
            Ok(Box::new(IPTVApp::new(cc)))
        }),
    )
}
