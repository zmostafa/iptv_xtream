use sled::Db;

/// Raw poster/icon bytes keyed by URL, so posters are only downloaded once.
#[derive(Debug, Clone)]
pub struct ImageCache {
    db: Db,
}

impl ImageCache {
    pub fn new(path: &std::path::Path) -> Self {
        log::info!("[DB] Opening image cache {}", path.display());
        let db = sled::open(path).expect("Failed to open image cache");
        ImageCache { db }
    }

    pub fn save_image(&self, key: &str, image_data: &[u8]) {
        if let Err(err) = self.db.insert(key, image_data) {
            log::error!("[DB] Failed to cache image {key}: {err}");
        }
    }

    pub fn load_image(&self, key: &str) -> Option<Vec<u8>> {
        self.db.get(key).ok().flatten().map(|v| v.to_vec())
    }
}
