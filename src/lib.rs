pub mod api;
pub mod db;
pub mod downloads;
#[cfg(target_os = "ios")]
pub mod ios;
pub mod metadata;
pub mod models;
pub mod paths;
pub mod player;
pub mod pro;
pub mod parental;
pub mod profiles;
pub mod search;
pub mod stremio;
pub mod sync;
pub mod ui;

pub use ui::run;
