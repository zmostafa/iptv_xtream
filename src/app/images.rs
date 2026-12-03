//! egui image loader for posters and channel logos.
//!
//! Bytes come from the sled image cache or the network (the cache is filled on first fetch),
//! and are decoded off the UI thread at roughly the displayed size: a grid of a few hundred
//! full-resolution posters would otherwise take gigabytes of texture memory.

use crate::api::fetch_image;
use crate::db::ImageCache;
use egui::load::{ImageLoadResult, ImageLoader, ImagePoll, LoadError, SizeHint};
use egui::{ColorImage, Context};
use isahc::HttpClient;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::runtime::Handle;
use tokio::sync::Semaphore;

enum Entry {
    Pending,
    Ready(Arc<ColorImage>),
    Failed(String),
}

pub struct PosterLoader {
    cache: ImageCache,
    client: HttpClient,
    runtime: Handle,
    entries: Arc<Mutex<HashMap<String, Entry>>>,
    pending: Arc<AtomicUsize>,
    downloads: Arc<Semaphore>,
}

impl PosterLoader {
    pub fn new(cache: ImageCache, client: HttpClient, runtime: Handle) -> Self {
        PosterLoader {
            cache,
            client,
            runtime,
            entries: Default::default(),
            pending: Default::default(),
            downloads: Arc::new(Semaphore::new(8)),
        }
    }

    fn spawn(&self, ctx: &Context, uri: &str, key: String, max_side: u32) {
        let cache = self.cache.clone();
        let client = self.client.clone();
        let entries = self.entries.clone();
        let pending = self.pending.clone();
        let downloads = self.downloads.clone();
        let ctx = ctx.clone();
        let uri = uri.to_owned();
        pending.fetch_add(1, Ordering::Relaxed);
        self.runtime.spawn(async move {
            let bytes = match cache.load_image(&uri) {
                Some(bytes) => Ok(bytes),
                None => {
                    let _permit = downloads.acquire().await;
                    fetch_image(&client, &uri).await.map(|bytes| {
                        cache.save_image(&uri, &bytes);
                        bytes
                    })
                }
            };
            let entry = match bytes {
                Ok(bytes) => tokio::task::spawn_blocking(move || decode(&bytes, max_side))
                    .await
                    .unwrap_or_else(|e| Err(e.to_string())),
                Err(err) => Err(err.to_string()),
            }
            .map_or_else(Entry::Failed, |image| Entry::Ready(Arc::new(image)));
            entries.lock().unwrap().insert(key, entry);
            pending.fetch_sub(1, Ordering::Relaxed);
            ctx.request_repaint();
        });
    }
}

fn decode(bytes: &[u8], max_side: u32) -> Result<ColorImage, String> {
    let image = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    let image = if image.width().max(image.height()) > max_side {
        image.thumbnail(max_side, max_side)
    } else {
        image
    };
    let rgba = image.to_rgba8();
    Ok(ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    ))
}

impl ImageLoader for PosterLoader {
    fn id(&self) -> &str {
        concat!(module_path!(), "::PosterLoader")
    }

    fn load(&self, ctx: &Context, uri: &str, size_hint: SizeHint) -> ImageLoadResult {
        if !(uri.starts_with("http://") || uri.starts_with("https://")) {
            return Err(LoadError::NotSupported);
        }
        let requested = match size_hint {
            SizeHint::Width(w) => w,
            SizeHint::Height(h) => h,
            SizeHint::Size { width, height, .. } => width.max(height),
            SizeHint::Scale(_) => 1024,
        };
        // Bucket sizes so small layout changes don't trigger a re-decode.
        let max_side = requested.next_power_of_two().clamp(256, 2048);
        let key = format!("{uri}@{max_side}");

        let mut entries = self.entries.lock().unwrap();
        match entries.get(&key) {
            Some(Entry::Ready(image)) => Ok(ImagePoll::Ready {
                image: image.clone(),
            }),
            Some(Entry::Pending) => Ok(ImagePoll::Pending { size: None }),
            Some(Entry::Failed(err)) => Err(LoadError::Loading(err.clone())),
            None => {
                entries.insert(key.clone(), Entry::Pending);
                drop(entries);
                self.spawn(ctx, uri, key, max_side);
                Ok(ImagePoll::Pending { size: None })
            }
        }
    }

    fn forget(&self, uri: &str) {
        let prefix = format!("{uri}@");
        self.entries
            .lock()
            .unwrap()
            .retain(|key, entry| matches!(entry, Entry::Pending) || !key.starts_with(&prefix));
    }

    fn forget_all(&self) {
        self.entries
            .lock()
            .unwrap()
            .retain(|_, entry| matches!(entry, Entry::Pending));
    }

    fn byte_size(&self) -> usize {
        self.entries
            .lock()
            .unwrap()
            .values()
            .map(|entry| match entry {
                Entry::Ready(image) => image.width() * image.height() * 4,
                _ => 0,
            })
            .sum()
    }

    fn has_pending(&self) -> bool {
        self.pending.load(Ordering::Relaxed) > 0
    }
}
