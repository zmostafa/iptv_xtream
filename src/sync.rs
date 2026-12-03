use crate::api::{ApiError, Xtream};
use crate::db::Database;

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct RefreshSummary {
    pub live: usize,
    pub movies: usize,
    pub series: usize,
}

/// Downloads every category and stream list, one request at a time (panels ban bursts), and
/// replaces the cached copies only once everything arrived.
pub async fn refresh_content(api: &Xtream, db: &Database) -> Result<RefreshSummary, ApiError> {
    let live_categories = api.live_categories().await?;
    let vod_categories = api.vod_categories().await?;
    let series_categories = api.series_categories().await?;
    let live = api.live_streams().await?;
    let movies = api.vod_streams().await?;
    let series = api.series().await?;

    let summary = RefreshSummary {
        live: live.len(),
        movies: movies.len(),
        series: series.len(),
    };
    let db = db.clone();
    let counts = summary.clone();
    tokio::task::spawn_blocking(move || {
        db.save("content_counts", &counts);
        db.save_live_categories(&live_categories);
        db.save_movies_categories(&vod_categories);
        db.save_series_categories(&series_categories);
        db.replace_live_streams(live);
        db.replace_movies(movies);
        db.replace_series(series);
        db.mark_refreshed();
        db.flush();
    })
    .await
    .map_err(|e| ApiError::InvalidResponse(e.to_string()))?;

    log::info!(
        "[SYNC] {} live streams, {} movies, {} series",
        summary.live,
        summary.movies,
        summary.series
    );
    Ok(summary)
}
