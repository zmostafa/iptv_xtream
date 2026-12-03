use super::rtl;
use egui::load::TexturePoll;
use egui::{Align, Align2, Color32, FontId, Image, Label, Layout, Rect, Response, Sense, Stroke, Ui, Vec2};

pub const CARD_WIDTH: f32 = 160.0;
pub const POSTER_SIZE: Vec2 = Vec2::new(CARD_WIDTH, 236.0);
pub const LOGO_SIZE: Vec2 = Vec2::new(CARD_WIDTH, 110.0);
const GAP: f32 = 14.0;
const TITLE_LINES: usize = 2;
const TITLE_HEIGHT: f32 = 40.0;
const ACTIONS_HEIGHT: f32 = 26.0;

pub fn card_height(image: Vec2) -> f32 {
    image.y + TITLE_HEIGHT + ACTIONS_HEIGHT + 12.0
}

/// A virtualized grid: only the visible rows are laid out, so categories with thousands of
/// entries scroll smoothly.
pub fn grid<T>(ui: &mut Ui, id: &str, items: &[T], image: Vec2, mut card: impl FnMut(&mut Ui, &T)) {
    if items.is_empty() {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| ui.weak("Nothing here yet."));
        return;
    }
    let height = card_height(image);
    let columns = (((ui.available_width() + GAP) / (CARD_WIDTH + GAP)).floor() as usize).max(1);
    let rows = items.len().div_ceil(columns);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(GAP);
        egui::ScrollArea::vertical()
            .id_salt(id)
            .auto_shrink(false)
            .show_rows(ui, height, rows, |ui, range| {
                for row in range {
                    let start = row * columns;
                    let end = (start + columns).min(items.len());
                    ui.horizontal(|ui| {
                        for item in &items[start..end] {
                            let size = Vec2::new(CARD_WIDTH, height);
                            ui.allocate_ui_with_layout(size, Layout::top_down(Align::Center), |ui| {
                                ui.set_min_size(size);
                                ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                                card(ui, item);
                            });
                        }
                    });
                }
            });
    });
}

/// Poster or logo with a placeholder while it loads (or when there is none).
pub fn poster(ui: &mut Ui, url: &str, size: Vec2, watched: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let radius = 8.0;
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, radius, ui.visuals().extreme_bg_color);

    let mut drawn = false;
    if url.starts_with("http") {
        let image = Image::new(url).corner_radius(radius).fit_to_exact_size(size);
        match image.load_for_size(ui.ctx(), size) {
            Ok(TexturePoll::Ready { texture }) => {
                let fitted = fit(texture.size, rect);
                image.paint_at(ui, fitted);
                drawn = true;
            }
            Ok(TexturePoll::Pending { .. }) => {
                ui.put(Rect::from_center_size(rect.center(), Vec2::splat(20.0)), egui::Spinner::new());
                drawn = true;
            }
            Err(_) => {}
        }
    }
    if !drawn {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "🎬",
            FontId::proportional(36.0),
            ui.visuals().weak_text_color(),
        );
    }
    if watched {
        let badge = Rect::from_min_size(rect.right_top() + Vec2::new(-30.0, 6.0), Vec2::splat(24.0));
        painter.rect_filled(badge, 12.0, Color32::from_rgb(30, 140, 70));
        painter.text(badge.center(), Align2::CENTER_CENTER, "✔", FontId::proportional(14.0), Color32::WHITE);
    }
    if response.hovered() {
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(2.0, ui.visuals().selection.stroke.color),
            egui::StrokeKind::Inside,
        );
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// Largest rect with the image's aspect ratio centered in `rect`.
fn fit(image: Vec2, rect: Rect) -> Rect {
    if image.x <= 0.0 || image.y <= 0.0 {
        return rect;
    }
    let scale = (rect.width() / image.x).min(rect.height() / image.y);
    Rect::from_center_size(rect.center(), image * scale)
}

/// Card title, centered, at most two lines, RTL-aware.
pub fn card_title(ui: &mut Ui, text: &str) -> Response {
    let font = FontId::proportional(13.5);
    let color = ui.visuals().text_color();
    let job = rtl::wrapped_job(ui, text, font, color, CARD_WIDTH, TITLE_LINES);
    let label = Label::new(job).halign(Align::Center);
    let label = if rtl::has_rtl(text) { label.extend() } else { label.wrap() };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(CARD_WIDTH, TITLE_HEIGHT), Sense::hover());
    ui.put(rect, label).on_hover_text(text)
}

pub fn favorite_button(ui: &mut Ui, favorite: bool) -> Response {
    let (icon, color, hint) = if favorite {
        ("★", Color32::from_rgb(250, 200, 40), "Remove from favorites")
    } else {
        ("☆", ui.visuals().weak_text_color(), "Add to favorites")
    };
    ui.add(egui::Button::new(egui::RichText::new(icon).size(18.0).color(color)).frame(false))
        .on_hover_text(hint)
}

pub fn filter_box(ui: &mut Ui, filter: &mut String, hint: &str) {
    ui.add(
        egui::TextEdit::singleline(filter)
            .hint_text(hint)
            .desired_width(280.0),
    );
}

pub fn heading(ui: &mut Ui, text: &str) {
    rtl::label(ui, text, FontId::proportional(22.0), ui.visuals().strong_text_color());
}
