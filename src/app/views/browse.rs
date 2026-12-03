use crate::app::rtl;
use crate::app::state::{AppView, IPTVApp, Section};
use crate::app::widgets::{self, LOGO_SIZE, POSTER_SIZE};
use crate::db::FavoriteKind;
use crate::models::{Category, LiveStream, Movie, SeriesInfo};
use egui::{FontId, Sense, Stroke, Ui, Vec2};

fn header(app: &mut IPTVApp, ui: &mut Ui, title: &str, shown: usize, total: usize) {
    ui.horizontal(|ui| {
        widgets::heading(ui, title);
        ui.weak(if shown == total {
            format!("{total}")
        } else {
            format!("{shown} of {total}")
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            widgets::filter_box(ui, &mut app.filter, "Filter…");
        });
    });
    ui.add_space(8.0);
}

pub fn categories(app: &mut IPTVApp, ui: &mut Ui, section: Section) {
    let categories = app.categories.get(&section).cloned().unwrap_or_default();
    let indices = app.filtered(&categories, |c| &c.category_name);
    let title = match section {
        Section::Live => "Live TV",
        Section::Movies => "Movies",
        Section::Series => "Series",
    };
    header(app, ui, title, indices.len(), categories.len());
    if categories.is_empty() {
        ui.weak("No categories cached yet. Press ⟳ Update to fetch your playlist.");
        return;
    }

    let size = Vec2::new(250.0, 46.0);
    let gap = 10.0;
    let columns = (((ui.available_width() + gap) / (size.x + gap)).floor() as usize).max(1);
    let width = (ui.available_width() - gap * (columns as f32 - 1.0)) / columns as f32;
    let size = Vec2::new(width.max(120.0), size.y);
    let rows = indices.len().div_ceil(columns);

    let mut open = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(gap);
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show_rows(ui, size.y, rows, |ui, range| {
                for row in range {
                    ui.horizontal(|ui| {
                        for &i in indices.iter().skip(row * columns).take(columns) {
                            let category = &categories[i];
                            if chip(ui, &category.category_name, size).clicked() {
                                open = Some(category.clone());
                            }
                        }
                    });
                }
            });
    });
    if let Some(category) = open {
        app.open_category(section, category);
    }
}

fn chip(ui: &mut Ui, text: &str, size: Vec2) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let visuals = ui.style().interact(&response);
        ui.painter()
            .rect(rect, 8.0, visuals.bg_fill, visuals.bg_stroke, egui::StrokeKind::Inside);
        let job = rtl::wrapped_job(ui, text, FontId::proportional(15.0), visuals.text_color(), rect.width() - 20.0, 1);
        let galley = ui.fonts_mut(|f| f.layout_job(job));
        let pos = rect.center() - galley.size() / 2.0;
        ui.painter().galley(pos, galley, visuals.text_color());
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }
    response.on_hover_text(text)
}

pub fn live_streams(app: &mut IPTVApp, ui: &mut Ui, category: &Category, streams: &[LiveStream]) {
    let indices = app.filtered(streams, |s| &s.name);
    header(app, ui, &category.category_name, indices.len(), streams.len());
    let visible: Vec<&LiveStream> = indices.iter().map(|&i| &streams[i]).collect();
    widgets::grid(ui, "live", &visible, LOGO_SIZE, |ui, stream| live_card(app, ui, stream));
}

pub fn movies(app: &mut IPTVApp, ui: &mut Ui, category: &Category, movies: &[Movie]) {
    let indices = app.filtered(movies, |m| &m.name);
    header(app, ui, &category.category_name, indices.len(), movies.len());
    let visible: Vec<&Movie> = indices.iter().map(|&i| &movies[i]).collect();
    widgets::grid(ui, "movies", &visible, POSTER_SIZE, |ui, movie| movie_card(app, ui, movie));
}

pub fn series(app: &mut IPTVApp, ui: &mut Ui, category: &Category, series: &[SeriesInfo]) {
    let indices = app.filtered(series, |s| &s.name);
    header(app, ui, &category.category_name, indices.len(), series.len());
    let visible: Vec<&SeriesInfo> = indices.iter().map(|&i| &series[i]).collect();
    widgets::grid(ui, "series", &visible, POSTER_SIZE, |ui, series| series_card(app, ui, series));
}

pub fn live_card(app: &mut IPTVApp, ui: &mut Ui, stream: &LiveStream) {
    if widgets::poster(ui, stream.logo().unwrap_or_default(), LOGO_SIZE, false)
        .on_hover_text("Play")
        .clicked()
    {
        app.play_live(stream);
    }
    widgets::card_title(ui, &stream.name);
    ui.horizontal(|ui| {
        if ui.small_button("▶ Play").clicked() {
            app.play_live(stream);
        }
        let category = stream.category_id.clone().unwrap_or_default();
        let id = stream.stream_id as i64;
        if widgets::favorite_button(ui, app.db.is_favorite(FavoriteKind::Live, id)).clicked() {
            app.db.toggle_favorite(FavoriteKind::Live, &category, id);
        }
    });
}

pub fn movie_card(app: &mut IPTVApp, ui: &mut Ui, movie: &Movie) {
    let watched = app.db.is_watched(movie.stream_id);
    if widgets::poster(ui, movie.poster().unwrap_or_default(), POSTER_SIZE, watched).clicked() {
        app.navigate(AppView::MovieDetails(movie.clone()));
    }
    widgets::card_title(ui, &movie.name);
    ui.horizontal(|ui| {
        if ui.small_button("▶ Play").clicked() {
            app.play_movie(movie);
        }
        let id = movie.stream_id as i64;
        if widgets::favorite_button(ui, app.db.is_favorite(FavoriteKind::Movie, id)).clicked() {
            app.db.toggle_favorite(FavoriteKind::Movie, &movie.category_id, id);
        }
        if app.downloads.is_running(movie.stream_id) {
            ui.weak("⬇").on_hover_text("Downloading");
        } else if app.db.get_download_path(movie.stream_id).is_some() {
            ui.weak("💾").on_hover_text("Downloaded");
        }
        if let Some(rating) = movie.rating() {
            ui.weak(format!("★ {rating:.1}"));
        }
    });
}

pub fn series_card(app: &mut IPTVApp, ui: &mut Ui, series: &SeriesInfo) {
    if widgets::poster(ui, series.poster().unwrap_or_default(), POSTER_SIZE, false).clicked() {
        app.navigate(AppView::SeriesDetails(series.clone()));
    }
    widgets::card_title(ui, &series.name);
    ui.horizontal(|ui| {
        if ui.small_button("Episodes").clicked() {
            app.navigate(AppView::SeriesDetails(series.clone()));
        }
        let category = series.category_id.clone().unwrap_or_default();
        if widgets::favorite_button(ui, app.db.is_favorite(FavoriteKind::Series, series.series_id)).clicked() {
            app.db.toggle_favorite(FavoriteKind::Series, &category, series.series_id);
        }
        if let Some(rating) = series.rating() {
            ui.weak(format!("★ {rating:.1}"));
        }
    });
}

/// Small tab strip; returns the selected index.
pub fn tabs(ui: &mut Ui, selected: &mut usize, labels: &[String]) {
    ui.horizontal(|ui| {
        for (i, label) in labels.iter().enumerate() {
            if ui.selectable_label(*selected == i, label).clicked() {
                *selected = i;
            }
        }
    });
    let rect = ui.available_rect_before_wrap();
    ui.painter().line_segment(
        [rect.left_top(), rect.right_top()],
        Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color),
    );
    ui.add_space(8.0);
}
