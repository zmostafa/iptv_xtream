mod browse;
mod details;
mod home;
mod library;
mod login;
mod settings;

use super::state::{AppView, IPTVApp, Section};
use super::video::PlayerAction;
use egui::{Color32, Ui};
use std::sync::Arc;

pub fn show(app: &mut IPTVApp, ui: &mut Ui) {
    if matches!(app.view, AppView::Player) {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(Color32::BLACK))
            .show(ui, |ui| {
                if let PlayerAction::Close = app.video.ui(ui, &app.db) {
                    app.back();
                }
            });
        return;
    }

    if !matches!(app.view, AppView::Login) {
        top_bar(app, ui);
    }
    status_bar(app, ui);

    egui::CentralPanel::default().show(ui, |ui| match app.view.clone() {
        AppView::Login => login::show(app, ui),
        AppView::Home => home::show(app, ui),
        AppView::Categories(section) => browse::categories(app, ui, section),
        AppView::LiveStreams { category, streams } => browse::live_streams(app, ui, &category, &streams),
        AppView::Movies { category, movies } => browse::movies(app, ui, &category, &movies),
        AppView::SeriesList { category, series } => browse::series(app, ui, &category, &series),
        AppView::MovieDetails(movie) => details::movie(app, ui, &movie),
        AppView::SeriesDetails(series) => details::series(app, ui, &series),
        AppView::Search => library::search(app, ui),
        AppView::Favorites(lists) => library::favorites(app, ui, &lists),
        AppView::Recent(lists) => library::recent(app, ui, &lists),
        AppView::Settings => settings::show(app, ui),
        AppView::Player => {}
    });
}

fn section_of(view: &AppView) -> Option<Section> {
    match view {
        AppView::Categories(s) => Some(*s),
        AppView::LiveStreams { .. } => Some(Section::Live),
        AppView::Movies { .. } | AppView::MovieDetails(_) => Some(Section::Movies),
        AppView::SeriesList { .. } | AppView::SeriesDetails(_) => Some(Section::Series),
        _ => None,
    }
}

fn top_bar(app: &mut IPTVApp, ui: &mut Ui) {
    egui::Panel::top("nav").show(ui, |ui| {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let can_go_back = !app.history.is_empty();
            if ui
                .add_enabled(can_go_back, egui::Button::new("⬅"))
                .on_hover_text("Back (Alt+←)")
                .clicked()
                || can_go_back && ui.input(|i| i.modifiers.alt && i.key_pressed(egui::Key::ArrowLeft))
            {
                app.back();
                return;
            }
            ui.separator();

            let section = section_of(&app.view);
            let tab = |ui: &mut Ui, selected: bool, text: &str| ui.selectable_label(selected, text).clicked();
            if tab(ui, matches!(app.view, AppView::Home), "🏠 Home") {
                app.open_root(AppView::Home);
            }
            if tab(ui, section == Some(Section::Live), "📺 Live TV") {
                app.open_root(AppView::Categories(Section::Live));
            }
            if tab(ui, section == Some(Section::Movies), "🎬 Movies") {
                app.open_root(AppView::Categories(Section::Movies));
            }
            if tab(ui, section == Some(Section::Series), "🎞 Series") {
                app.open_root(AppView::Categories(Section::Series));
            }
            if tab(ui, matches!(app.view, AppView::Search), "🔍 Search") {
                app.open_root(AppView::Search);
            }
            if tab(ui, matches!(app.view, AppView::Favorites(_)), "★ Favorites") {
                let lists = Arc::new(app.favorites());
                app.open_root(AppView::Favorites(lists));
            }
            if tab(ui, matches!(app.view, AppView::Recent(_)), "🕘 Recent") {
                let lists = Arc::new(app.recent());
                app.open_root(AppView::Recent(lists));
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if tab(ui, matches!(app.view, AppView::Settings), "⚙ Settings") {
                    app.open_root(AppView::Settings);
                }
                if ui
                    .add_enabled(app.busy.is_none(), egui::Button::new("⟳ Update"))
                    .on_hover_text("Fetch the latest channels, movies and series")
                    .clicked()
                {
                    app.refresh_content();
                }
            });
        });
        ui.add_space(2.0);
    });
}

fn status_bar(app: &mut IPTVApp, ui: &mut Ui) {
    let downloads = app.downloads.running();
    let external = app.video.external_running();
    if app.busy.is_none() && app.message.is_none() && downloads == 0 && !external {
        return;
    }
    egui::Panel::bottom("status").show(ui, |ui| {
        ui.horizontal(|ui| {
            if let Some(busy) = &app.busy {
                ui.spinner();
                ui.label(busy);
                ui.separator();
            }
            if let Some(message) = &app.message {
                let color = if message.error {
                    Color32::LIGHT_RED
                } else {
                    ui.visuals().text_color()
                };
                super::rtl::label(ui, &message.text, egui::FontId::proportional(14.0), color);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if external && ui.button("Stop mpv").clicked() {
                    app.video.stop_external();
                }
                if downloads > 0 {
                    ui.label(format!("⬇ {downloads} downloading"));
                }
            });
        });
    });
    if app.busy.is_some() || app.message.is_some() || external {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
    }
}
