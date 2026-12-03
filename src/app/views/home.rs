use crate::app::state::{AppView, IPTVApp, Section};
use egui::{include_image, Align2, Color32, FontId, ImageSource, Rect, Sense, Stroke, Ui, Vec2};
use std::sync::Arc;

enum Tile {
    Section(Section),
    Search,
    Favorites,
    Recent,
    Update,
}

pub fn show(app: &mut IPTVApp, ui: &mut Ui) {
    let full = ui.max_rect();
    egui::Image::new(include_image!("../../../assets/background.jpg"))
        .paint_at(ui, cover(full, Vec2::new(1920.0, 1080.0)));
    ui.painter().rect_filled(full, 0.0, Color32::from_black_alpha(150));

    let tiles: [(Tile, &str, Option<ImageSource<'static>>); 7] = [
        (Tile::Section(Section::Live), "Live TV", Some(include_image!("../../../assets/tv.svg"))),
        (Tile::Section(Section::Movies), "Movies", Some(include_image!("../../../assets/movies.svg"))),
        (Tile::Section(Section::Series), "Series", Some(include_image!("../../../assets/series.svg"))),
        (Tile::Search, "Search", None),
        (Tile::Favorites, "Favorites", None),
        (Tile::Recent, "Recently watched", None),
        (Tile::Update, "Update content", Some(include_image!("../../../assets/update.svg"))),
    ];

    let size = Vec2::new(200.0, 150.0);
    let gap = 20.0;
    let columns = (((full.width() - 40.0 + gap) / (size.x + gap)).floor() as usize).clamp(1, 4);
    let rows = tiles.len().div_ceil(columns);
    let grid_size = Vec2::new(
        columns as f32 * (size.x + gap) - gap,
        rows as f32 * (size.y + gap) - gap,
    );
    let origin = full.center() - grid_size / 2.0;

    if !app.has_content() {
        let text = if app.busy.is_some() {
            "Downloading your playlist…"
        } else {
            "No content yet. Press \"Update content\" to fetch your playlist."
        };
        ui.painter().text(
            origin - Vec2::new(-grid_size.x / 2.0, 30.0),
            Align2::CENTER_CENTER,
            text,
            FontId::proportional(18.0),
            Color32::WHITE,
        );
    }

    for (i, (tile, label, icon)) in tiles.into_iter().enumerate() {
        let (row, col) = (i / columns, i % columns);
        let rect = Rect::from_min_size(
            origin + Vec2::new(col as f32 * (size.x + gap), row as f32 * (size.y + gap)),
            size,
        );
        let response = ui.interact(rect, ui.scope_id().with(("home_tile", i)), Sense::click());
        let fill = if response.hovered() {
            Color32::from_rgba_unmultiplied(60, 90, 140, 220)
        } else {
            Color32::from_rgba_unmultiplied(30, 34, 44, 210)
        };
        ui.painter().rect(rect, 14.0, fill, Stroke::new(1.0, Color32::from_white_alpha(40)), egui::StrokeKind::Inside);

        let icon_rect = Rect::from_center_size(rect.center() - Vec2::new(0.0, 16.0), Vec2::splat(64.0));
        match icon {
            Some(icon) => {
                egui::Image::new(icon)
                    .tint(Color32::WHITE)
                    .fit_to_exact_size(icon_rect.size())
                    .paint_at(ui, icon_rect);
            }
            None => {
                let glyph = match tile {
                    Tile::Search => "🔍",
                    Tile::Favorites => "★",
                    _ => "🕘",
                };
                ui.painter().text(
                    icon_rect.center(),
                    Align2::CENTER_CENTER,
                    glyph,
                    FontId::proportional(48.0),
                    Color32::WHITE,
                );
            }
        }
        ui.painter().text(
            rect.center_bottom() - Vec2::new(0.0, 24.0),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(18.0),
            Color32::WHITE,
        );
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if response.clicked() {
            match tile {
                Tile::Section(section) => app.open_root(AppView::Categories(section)),
                Tile::Search => app.open_root(AppView::Search),
                Tile::Favorites => {
                    let lists = Arc::new(app.favorites());
                    app.open_root(AppView::Favorites(lists));
                }
                Tile::Recent => {
                    let lists = Arc::new(app.recent());
                    app.open_root(AppView::Recent(lists));
                }
                Tile::Update => app.refresh_content(),
            }
        }
    }
}

/// `image`-shaped rect covering `area` (like CSS `background-size: cover`).
fn cover(area: Rect, image: Vec2) -> Rect {
    let scale = (area.width() / image.x).max(area.height() / image.y);
    Rect::from_center_size(area.center(), image * scale)
}
