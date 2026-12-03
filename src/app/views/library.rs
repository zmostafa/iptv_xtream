use super::browse::{live_card, movie_card, series_card, tabs};
use crate::app::state::{AppView, IPTVApp, Library};
use crate::app::widgets::{self, LOGO_SIZE, POSTER_SIZE};
use egui::Ui;
use std::sync::Arc;

/// Tabs over a library's non-empty lists, then the grid for the selected one.
fn library_tabs(app: &mut IPTVApp, ui: &mut Ui, id: &str, lists: &Library, empty: &str) {
    let mut sections = Vec::new();
    if !lists.movies.is_empty() {
        sections.push((0, format!("Movies ({})", lists.movies.len())));
    }
    if !lists.series.is_empty() {
        sections.push((1, format!("Series ({})", lists.series.len())));
    }
    if !lists.live.is_empty() {
        sections.push((2, format!("Live TV ({})", lists.live.len())));
    }
    if sections.is_empty() {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| ui.weak(empty));
        return;
    }
    let mut selected = app.tab.min(sections.len() - 1);
    let labels: Vec<String> = sections.iter().map(|(_, l)| l.clone()).collect();
    tabs(ui, &mut selected, &labels);
    app.tab = selected;

    match sections[selected].0 {
        0 => widgets::grid(ui, &format!("{id}_movies"), &lists.movies, POSTER_SIZE, |ui, m| {
            movie_card(app, ui, m)
        }),
        1 => widgets::grid(ui, &format!("{id}_series"), &lists.series, POSTER_SIZE, |ui, s| {
            series_card(app, ui, s)
        }),
        _ => widgets::grid(ui, &format!("{id}_live"), &lists.live, LOGO_SIZE, |ui, l| {
            live_card(app, ui, l)
        }),
    }
}

pub fn search(app: &mut IPTVApp, ui: &mut Ui) {
    app.build_search_index();
    ui.horizontal(|ui| {
        widgets::heading(ui, "Search");
        let response = ui.add(
            egui::TextEdit::singleline(&mut app.search.query)
                .hint_text("Movies, series and channels — Arabic or English")
                .desired_width(420.0),
        );
        if app.search.last_query.is_empty() && app.search.query.is_empty() {
            response.request_focus();
        }
        if app.search.indexing {
            ui.spinner();
            ui.weak("Indexing…");
        }
    });
    ui.add_space(8.0);
    app.run_search();

    if app.search.query.trim().chars().count() < 2 {
        ui.weak("Type at least two letters.");
        return;
    }
    let results = std::mem::take(&mut app.search.results);
    library_tabs(app, ui, "search", &results, "No matches.");
    app.search.results = results;
}

pub fn favorites(app: &mut IPTVApp, ui: &mut Ui, lists: &Library) {
    widgets::heading(ui, "Favorites");
    ui.add_space(8.0);
    library_tabs(app, ui, "favorites", lists, "Use ☆ on any channel, movie or series to add it here.");
}

pub fn recent(app: &mut IPTVApp, ui: &mut Ui, lists: &Library) {
    ui.horizontal(|ui| {
        widgets::heading(ui, "Recently watched");
        if !(lists.movies.is_empty() && lists.series.is_empty())
            && ui.small_button("Clear history").clicked()
        {
            app.db.clear_recently_watched();
            app.view = AppView::Recent(Arc::new(Library::default()));
        }
    });
    ui.add_space(8.0);
    library_tabs(app, ui, "recent", lists, "Nothing watched yet.");
}
