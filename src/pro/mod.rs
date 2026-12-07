//! Xtream Pro: what is unlocked, and how. The free app keeps everything it has today; Pro adds
//! features on top (see docs/MONETIZATION.md for the plan).
//!
//! Today a Pro licence key unlocks it (sold outside the app stores). App Store and Google Play
//! builds will add their own purchase sources here; the rest of the app only asks
//! [`Entitlements::allows`].

pub mod backup;
pub mod license;
pub mod sync;

use crate::db::Database;
pub use license::{License, LicenseError};

/// Database key holding the activated licence token.
pub const LICENSE_KEY: &str = "pro_license";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feature {
    /// Encrypted backup and restore of account, addons, favourites and history.
    EncryptedBackup,
    /// More than one profile (provider account).
    Profiles,
    /// TV guide per channel and catch-up playback.
    TvGuide,
    /// PIN that hides adult and chosen categories.
    ParentalLock,
    /// Favourites, history and resume points shared between devices.
    Sync,
    /// Several live channels on screen at once.
    MultiView,
    /// Accent colours and poster size.
    Themes,
    /// Next episodes of favourite series downloaded automatically.
    AutoDownload,
    /// Live channels recorded into Downloads.
    Recording,
}

impl Feature {
    pub fn name(self) -> &'static str {
        match self {
            Feature::EncryptedBackup => "Encrypted backup",
            Feature::Profiles => "Profiles",
            Feature::TvGuide => "TV guide and catch-up",
            Feature::ParentalLock => "Parental lock",
            Feature::Sync => "Sync across devices",
            Feature::MultiView => "Multi-view",
            Feature::Themes => "Themes and poster sizes",
            Feature::AutoDownload => "Automatic downloads",
            Feature::Recording => "Recording live TV",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Entitlements {
    license: Option<License>,
    /// Builds with the `full` feature, or debug builds run with `XTREAM_PRO=1`.
    dev_unlock: bool,
}

impl Entitlements {
    pub fn load(db: &Database, now: u64) -> Self {
        let license = db
            .get::<String>(LICENSE_KEY)
            .and_then(|token| match license::verify(&token, now) {
                Ok(license) => Some(license),
                Err(err) => {
                    log::warn!("[PRO] Stored licence no longer valid: {err}");
                    None
                }
            });
        Entitlements {
            license,
            dev_unlock: cfg!(feature = "full")
                || cfg!(debug_assertions) && std::env::var("XTREAM_PRO").is_ok_and(|v| v == "1"),
        }
    }

    pub fn is_pro(&self) -> bool {
        self.license.is_some() || self.dev_unlock
    }

    pub fn allows(&self, _feature: Feature) -> bool {
        self.is_pro()
    }

    pub fn license(&self) -> Option<&License> {
        self.license.as_ref()
    }

    /// Checks and stores `token`.
    pub fn activate(&mut self, db: &Database, token: &str, now: u64) -> Result<&License, LicenseError> {
        let license = license::verify(token, now)?;
        let compact: String = token.chars().filter(|c| !c.is_whitespace()).collect();
        db.save(LICENSE_KEY, &compact);
        db.flush();
        Ok(self.license.insert(license))
    }

    pub fn deactivate(&mut self, db: &Database) {
        db.remove(LICENSE_KEY);
        self.license = None;
    }
}
