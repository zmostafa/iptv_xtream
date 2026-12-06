pub mod de;
pub mod display;
pub mod epg;
pub mod live;
pub mod movies;
pub mod series;
#[cfg(test)]
mod fixtures;

pub use live::{AccountInfo, Category, LiveStream};
pub use movies::{Movie, MovieDetails, RecentlyWatchedMovie};
pub use series::{Episode, RecentlyWatchedSerie, Series, SeriesInfo};
