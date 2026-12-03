use crate::app::rtl;
use crate::app::state::{episode_title, IPTVApp};
use crate::app::widgets;
use crate::db::FavoriteKind;
use crate::downloads::DownloadState;
use crate::models::{Episode, Movie, SeriesInfo};
use egui::{Color32, FontId, RichText, Ui, Vec2};

const COVER: Vec2 = Vec2::new(260.0, 384.0);

fn meta_line(ui: &mut Ui, parts: &[Option<String>]) {
    let text = parts.iter().flatten().map(String::as_str).collect::<Vec<_>>().join("  ·  ");
    if !text.is_empty() {
        rtl::label(ui, &text, FontId::proportional(14.0), ui.visuals().weak_text_color());
    }
}

fn field(ui: &mut Ui, name: &str, value: Option<&str>) {
    let Some(value) = value else {
        return;
    };
    ui.add_space(6.0);
    ui.label(RichText::new(name).strong());
    rtl::paragraph(ui, value, FontId::proportional(14.0), ui.visuals().text_color(), 4);
}

fn rating_text(rating: Option<f32>) -> Option<String> {
    rating.map(|r| format!("★ {r:.1}"))
}

enum DownloadAction {
    Start,
    Cancel,
    Delete,
}

/// Download button / progress / delete for one stream id.
fn download_controls(app: &IPTVApp, ui: &mut Ui, id: u32, small: bool) -> Option<DownloadAction> {
    let button = |ui: &mut Ui, text: &str| {
        if small {
            ui.small_button(text)
        } else {
            ui.button(text)
        }
    };
    let active = app.downloads.get(id);
    match active.as_ref().map(|d| (d.state(), d.progress())) {
        Some((DownloadState::Running, progress)) => {
            let bar = egui::ProgressBar::new(progress).desired_width(if small { 90.0 } else { 160.0 });
            ui.add(if progress > 0.0 { bar.show_percentage() } else { bar.animate(true) });
            if button(ui, "✖").on_hover_text("Cancel download").clicked() {
                return Some(DownloadAction::Cancel);
            }
            None
        }
        state => {
            if app.db.get_download_path(id).is_some() {
                ui.weak("💾 Downloaded");
                if button(ui, "🗑").on_hover_text("Delete the downloaded file").clicked() {
                    return Some(DownloadAction::Delete);
                }
                return None;
            }
            if matches!(state, Some((DownloadState::Failed, _))) {
                ui.colored_label(Color32::LIGHT_RED, "Download failed");
            }
            button(ui, "⬇ Download")
                .clicked()
                .then_some(DownloadAction::Start)
        }
    }
}

pub fn movie(app: &mut IPTVApp, ui: &mut Ui, movie: &Movie) {
    app.ensure_movie_details(movie.stream_id);
    let info = app
        .movie_details
        .get(&movie.stream_id)
        .map(|d| d.info.clone())
        .unwrap_or_default();
    let loading = !app.movie_details.contains_key(&movie.stream_id);
    let id = movie.stream_id;

    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.horizontal_top(|ui| {
            let cover = info.poster().or(movie.poster()).unwrap_or_default();
            widgets::poster(ui, cover, COVER, app.db.is_watched(id));
            ui.add_space(16.0);
            ui.vertical(|ui| {
                widgets::heading(ui, &movie.name);
                let release = info
                    .release_date()
                    .map(str::to_owned)
                    .or_else(|| movie.year().map(|y| y.to_string()));
                meta_line(
                    ui,
                    &[
                        release,
                        info.genre().map(str::to_owned),
                        info.duration(),
                        rating_text(info.rating().or(movie.rating())),
                    ],
                );
                ui.add_space(10.0);

                ui.horizontal(|ui| {
                    let resume = app.db.is_watched(id);
                    let label = if resume { "▶ Resume" } else { "▶ Play" };
                    if ui.button(RichText::new(label).size(16.0)).clicked() {
                        app.play_movie(movie);
                    }
                    let favorite = app.db.is_favorite(FavoriteKind::Movie, id as i64);
                    if widgets::favorite_button(ui, favorite).clicked() {
                        app.db.toggle_favorite(FavoriteKind::Movie, &movie.category_id, id as i64);
                    }
                    ui.separator();
                    match download_controls(app, ui, id, false) {
                        Some(DownloadAction::Start) => app.download_movie(movie),
                        Some(DownloadAction::Cancel) => app.downloads.cancel(id),
                        Some(DownloadAction::Delete) => app.db.remove_download(id),
                        None => {}
                    }
                });

                if loading {
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.weak("Loading details…");
                    });
                }
                field(ui, "Plot", info.plot());
                field(ui, "Cast", info.cast());
                field(ui, "Director", info.director());
                if let Some(trailer) = info.trailer() {
                    ui.add_space(6.0);
                    ui.hyperlink_to(
                        "▶ Watch trailer on YouTube",
                        format!("https://www.youtube.com/watch?v={trailer}"),
                    );
                }
            });
        });
    });
}

enum EpisodeAction {
    Play(usize),
    Download(Episode),
    Cancel(u32),
    Delete(u32),
}

pub fn series(app: &mut IPTVApp, ui: &mut Ui, series: &SeriesInfo) {
    let id = series.series_id;
    app.ensure_series_details(id);

    let details = app.series_details.get(&id);
    let info = details.map(|d| d.info.clone()).unwrap_or_default();
    let seasons = details.map(|d| d.sorted_seasons()).unwrap_or_default();
    let season = app
        .selected_season
        .get(&id)
        .filter(|s| seasons.contains(s))
        .cloned()
        .or_else(|| seasons.first().cloned());
    let episodes: Vec<Episode> = match (details, &season) {
        (Some(d), Some(s)) => {
            let mut list = d.episodes.get(s).cloned().unwrap_or_default();
            list.sort_by_key(|e| e.episode_num);
            list
        }
        _ => Vec::new(),
    };
    let loaded = details.is_some();

    let mut action = None;
    let mut select_season = None;
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.horizontal_top(|ui| {
            let cover = info.poster().or(series.poster()).unwrap_or_default();
            widgets::poster(ui, cover, COVER, false);
            ui.add_space(16.0);
            ui.vertical(|ui| {
                widgets::heading(ui, &series.name);
                meta_line(
                    ui,
                    &[
                        info.release_date().or(series.release_date()).map(str::to_owned),
                        info.genre().or(series.genre()).map(str::to_owned),
                        rating_text(info.rating().or(series.rating())),
                    ],
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if !episodes.is_empty() && ui.button(RichText::new("▶ Play season").size(16.0)).clicked() {
                        let start = episodes
                            .iter()
                            .position(|e| !app.db.is_watched(e.numeric_id()))
                            .unwrap_or(0);
                        action = Some(EpisodeAction::Play(start));
                    }
                    let category = series.category_id.clone().unwrap_or_default();
                    if widgets::favorite_button(ui, app.db.is_favorite(FavoriteKind::Series, id)).clicked() {
                        app.db.toggle_favorite(FavoriteKind::Series, &category, id);
                    }
                });
                field(ui, "Plot", info.plot().or(series.plot()));
                field(ui, "Cast", info.cast().or(series.cast()));
                field(ui, "Director", info.director().or(series.director()));
            });
        });
        ui.add_space(16.0);

        if !loaded {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.weak("Loading episodes…");
            });
            return;
        }
        if seasons.is_empty() {
            ui.weak("No episodes available.");
            return;
        }

        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Season").strong());
            for s in &seasons {
                if ui.selectable_label(season.as_ref() == Some(s), s).clicked() {
                    select_season = Some(s.clone());
                }
            }
        });
        ui.separator();

        for (index, episode) in episodes.iter().enumerate() {
            let episode_id = episode.numeric_id();
            ui.horizontal(|ui| {
                ui.set_min_height(72.0);
                let thumb = Vec2::new(128.0, 72.0);
                let watched = app.db.is_watched(episode_id);
                let image = episode.info.thumbnail().unwrap_or_default();
                if widgets::poster(ui, image, thumb, watched).clicked() {
                    action = Some(EpisodeAction::Play(index));
                }
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("E{:02}", episode.episode_num)).strong());
                        rtl::label(
                            ui,
                            &episode_title(&series.name, episode),
                            FontId::proportional(15.0),
                            ui.visuals().text_color(),
                        );
                    });
                    ui.horizontal(|ui| {
                        if ui.small_button("▶ Play").clicked() {
                            action = Some(EpisodeAction::Play(index));
                        }
                        match download_controls(app, ui, episode_id, true) {
                            Some(DownloadAction::Start) => action = Some(EpisodeAction::Download(episode.clone())),
                            Some(DownloadAction::Cancel) => action = Some(EpisodeAction::Cancel(episode_id)),
                            Some(DownloadAction::Delete) => action = Some(EpisodeAction::Delete(episode_id)),
                            None => {}
                        }
                        if let Some(duration) = episode.info.duration() {
                            ui.weak(duration);
                        }
                    });
                    if let Some(plot) = episode.info.plot() {
                        rtl::paragraph(
                            ui,
                            plot,
                            FontId::proportional(13.0),
                            ui.visuals().weak_text_color(),
                            2,
                        );
                    }
                });
            });
            ui.separator();
        }
    });

    if let Some(season) = select_season {
        app.selected_season.insert(id, season);
    }
    match action {
        Some(EpisodeAction::Play(start)) => app.play_episodes(series, &episodes, start),
        Some(EpisodeAction::Download(episode)) => app.download_episode(series, &episode),
        Some(EpisodeAction::Cancel(id)) => app.downloads.cancel(id),
        Some(EpisodeAction::Delete(id)) => app.db.remove_download(id),
        None => {}
    }
}
