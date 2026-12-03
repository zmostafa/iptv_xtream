//! Posters, backdrops and logos for the UI.
//!
//! Images load on demand (models ask for them when a row is shown), come from the sled cache
//! or the network, and are decoded off the UI thread at about the displayed size. Decoded
//! images are kept in a memory cache bounded by size, least recently used first out.

use super::runtime;
use crate::api::{fetch_image, Xtream};
use crate::db::ImageCache;
use isahc::HttpClient;
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock, RwLock};
use tokio::sync::Semaphore;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImageSize {
    Poster,
    Logo,
    Thumb,
    Backdrop,
}

impl ImageSize {
    fn max_side(self) -> u32 {
        match self {
            ImageSize::Poster => 480,
            ImageSize::Logo => 256,
            ImageSize::Thumb => 480,
            ImageSize::Backdrop => 1600,
        }
    }
}

const MAX_BYTES: usize = 320 * 1024 * 1024;

struct Loader {
    cache: ImageCache,
    client: HttpClient,
    downloads: Arc<Semaphore>,
}

static LOADER: OnceLock<Loader> = OnceLock::new();
/// Images hosted on the provider's panel go through its request gate.
static PANEL: RwLock<Option<Xtream>> = RwLock::new(None);

type Waiter = Box<dyn FnOnce()>;

#[derive(Default)]
struct Store {
    images: HashMap<String, (Image, u64, usize)>,
    pending: HashMap<String, Vec<Waiter>>,
    failed: HashSet<String>,
    tick: u64,
    bytes: usize,
}

thread_local! {
    static STORE: RefCell<Store> = RefCell::new(Store::default());
}

pub fn init(cache: ImageCache, client: HttpClient) {
    let _ = LOADER.set(Loader {
        cache,
        client,
        downloads: Arc::new(Semaphore::new(6)),
    });
}

pub fn set_panel(api: Xtream) {
    *PANEL.write().unwrap() = Some(api);
}

fn key(url: &str, size: ImageSize) -> String {
    format!("{size:?}|{url}")
}

/// The image if it is loaded. Otherwise starts loading it (once) and calls `ready` when it
/// arrives; failed images are not retried this session.
pub fn get(url: &str, size: ImageSize, ready: impl FnOnce() + 'static) -> Option<Image> {
    let key = key(url, size);
    let start = STORE.with(|store| {
        let mut store = store.borrow_mut();
        store.tick += 1;
        let tick = store.tick;
        if let Some(entry) = store.images.get_mut(&key) {
            entry.1 = tick;
            return Err(Some(entry.0.clone()));
        }
        if store.failed.contains(&key) {
            return Err(None);
        }
        match store.pending.get_mut(&key) {
            Some(waiters) => {
                waiters.push(Box::new(ready));
                Err(None)
            }
            None => {
                store.pending.insert(key.clone(), vec![Box::new(ready)]);
                Ok(())
            }
        }
    });
    match start {
        Err(found) => found,
        Ok(()) => {
            load(url.to_string(), size, key);
            None
        }
    }
}

/// Like [`get`] for a single property: `apply` runs now if the image is cached, or later.
pub fn with(url: &str, size: ImageSize, apply: impl Fn(Image) + 'static) {
    let apply = std::rc::Rc::new(apply);
    let later = apply.clone();
    let owned = url.to_string();
    if let Some(image) = get(url, size, move || {
        if let Some(image) = peek(&owned, size) {
            later(image);
        }
    }) {
        apply(image);
    }
}

pub fn peek(url: &str, size: ImageSize) -> Option<Image> {
    STORE.with(|store| store.borrow().images.get(&key(url, size)).map(|e| e.0.clone()))
}

fn load(url: String, size: ImageSize, key: String) {
    let Some(loader) = LOADER.get() else {
        return;
    };
    let cache = loader.cache.clone();
    let client = loader.client.clone();
    let downloads = loader.downloads.clone();
    let panel = PANEL.read().unwrap().clone().filter(|api| api.is_panel_url(&url));
    runtime::spawn(
        async move {
            let bytes = match cache.load_image(&url) {
                Some(bytes) => bytes,
                None => {
                    let _permit = downloads.acquire().await;
                    let fetched = match &panel {
                        Some(api) => api.fetch_panel_image(&url).await,
                        None => fetch_image(&client, &url).await,
                    };
                    let bytes = fetched.map_err(|e| e.to_string())?;
                    cache.save_image(&url, &bytes);
                    bytes
                }
            };
            tokio::task::spawn_blocking(move || decode(&bytes, size.max_side()))
                .await
                .map_err(|e| e.to_string())?
        },
        move |result: Result<SharedPixelBuffer<Rgba8Pixel>, String>| deliver(key, result),
    );
}

fn decode(bytes: &[u8], max_side: u32) -> Result<SharedPixelBuffer<Rgba8Pixel>, String> {
    let image = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    let image = if image.width().max(image.height()) > max_side {
        image.thumbnail(max_side, max_side)
    } else {
        image
    };
    let rgba = image.to_rgba8();
    Ok(SharedPixelBuffer::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height()))
}

fn deliver(key: String, result: Result<SharedPixelBuffer<Rgba8Pixel>, String>) {
    let waiters = STORE.with(|store| {
        let mut store = store.borrow_mut();
        let waiters = store.pending.remove(&key).unwrap_or_default();
        match result {
            Ok(buffer) => {
                let bytes = buffer.as_bytes().len();
                store.tick += 1;
                let tick = store.tick;
                store.bytes += bytes;
                store.images.insert(key, (Image::from_rgba8(buffer), tick, bytes));
                while store.bytes > MAX_BYTES && store.images.len() > 1 {
                    let Some(oldest) = store.images.iter().min_by_key(|(_, e)| e.1).map(|(k, _)| k.clone()) else {
                        break;
                    };
                    if let Some((_, _, size)) = store.images.remove(&oldest) {
                        store.bytes -= size;
                    }
                }
            }
            Err(err) => {
                log::debug!("[IMAGES] {err}");
                store.failed.insert(key);
            }
        }
        waiters
    });
    for waiter in waiters {
        waiter();
    }
}
