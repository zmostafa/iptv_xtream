//! Posters, backdrops and logos for the UI.
//!
//! Images load on demand (models ask for them when a row is shown), come from the disk cache
//! or the network, and are decoded off the UI thread at about the displayed size. Downloads are
//! cached already resized, so the disk cache holds what the UI shows rather than originals.
//! Decoded images are kept in a memory cache bounded by size, least recently used first out.

use super::runtime;
use crate::api::{fetch_image, Xtream};
use crate::db::ImageCache;
use image::ImageEncoder;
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
    /// Cast photos.
    Face,
    /// Title logos on the player's loading screen.
    Title,
    /// The loading screen's background: a small, blurred copy of the backdrop (stretched to the
    /// screen it stays soft).
    Blur,
}

impl ImageSize {
    fn max_side(self) -> u32 {
        match self {
            ImageSize::Poster => 480,
            ImageSize::Logo => 256,
            ImageSize::Thumb => 480,
            ImageSize::Backdrop => 1600,
            ImageSize::Face => 200,
            ImageSize::Title => 800,
            ImageSize::Blur => 192,
        }
    }
}

const MAX_BYTES: usize = 320 * 1024 * 1024;

struct Loader {
    cache: ImageCache,
    client: reqwest::Client,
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

pub fn init(cache: ImageCache, client: reqwest::Client) {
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
    let key_for_disk = key.clone();
    runtime::spawn(
        async move {
            if let Some(bytes) = cache.load_image(&key_for_disk) {
                if let Ok(Ok(buffer)) = tokio::task::spawn_blocking(move || decode(&bytes, size)).await {
                    return Ok(buffer);
                }
            }
            let bytes = {
                let _permit = downloads.acquire().await;
                match &panel {
                    Some(api) => api.fetch_panel_image(&url).await,
                    None => fetch_image(&client, &url).await,
                }
                .map_err(|e| e.to_string())?
            };
            tokio::task::spawn_blocking(move || {
                let (buffer, stored) = shrink(&bytes, size)?;
                cache.save_image(&key_for_disk, stored.as_deref().unwrap_or(&bytes));
                Ok(buffer)
            })
            .await
            .map_err(|e| e.to_string())?
        },
        move |result: Result<SharedPixelBuffer<Rgba8Pixel>, String>| deliver(key, result),
    );
}

fn decode(bytes: &[u8], size: ImageSize) -> Result<SharedPixelBuffer<Rgba8Pixel>, String> {
    let image = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    Ok(to_buffer(display(fit(image, size.max_side()), size)))
}

/// What is shown for a stored image: the image, blurred for [`ImageSize::Blur`] (the disk cache
/// keeps the unblurred small copy).
fn display(image: image::DynamicImage, size: ImageSize) -> image::DynamicImage {
    if size == ImageSize::Blur {
        image::DynamicImage::ImageRgba8(image::imageops::blur(&image.to_rgba8(), 5.0))
    } else {
        image
    }
}

fn fit(image: image::DynamicImage, max_side: u32) -> image::DynamicImage {
    if image.width().max(image.height()) > max_side {
        image.thumbnail(max_side, max_side)
    } else {
        image
    }
}

fn to_buffer(image: image::DynamicImage) -> SharedPixelBuffer<Rgba8Pixel> {
    let rgba = image.to_rgba8();
    SharedPixelBuffer::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height())
}

/// Decodes a download for display and, when it was larger than shown, re-encodes the resized
/// image for the disk cache (`None`: store the original, it is already small).
fn shrink(bytes: &[u8], size: ImageSize) -> Result<(SharedPixelBuffer<Rgba8Pixel>, Option<Vec<u8>>), String> {
    let max_side = size.max_side();
    let image = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    if image.width().max(image.height()) <= max_side {
        return Ok((to_buffer(display(image, size)), None));
    }
    let image = fit(image, max_side);
    let rgba = image.to_rgba8();
    let mut encoded = Vec::new();
    let transparent = rgba.pixels().any(|p| p.0[3] < 255);
    let written = if transparent {
        image::codecs::png::PngEncoder::new(&mut encoded).write_image(
            rgba.as_raw(),
            rgba.width(),
            rgba.height(),
            image::ExtendedColorType::Rgba8,
        )
    } else {
        let rgb = image::DynamicImage::ImageRgba8(rgba.clone()).to_rgb8();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, 85).encode_image(&rgb)
    };
    let buffer = if size == ImageSize::Blur {
        to_buffer(display(image::DynamicImage::ImageRgba8(rgba.clone()), size))
    } else {
        SharedPixelBuffer::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height())
    };
    Ok((buffer, written.ok().filter(|()| encoded.len() < bytes.len()).map(|()| encoded)))
}

/// The cached file of `url` at `size`, once it has been downloaded (for the iOS player).
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub fn cached_file(url: &str, size: ImageSize) -> Option<std::path::PathBuf> {
    let path = LOADER.get()?.cache.path(&key(url, size));
    path.exists().then_some(path)
}

/// True when loading `url` at `size` failed this session.
pub fn failed(url: &str, size: ImageSize) -> bool {
    STORE.with(|store| store.borrow().failed.contains(&key(url, size)))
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
