use crate::db::Database;
use isahc::config::Configurable;
use isahc::{HttpClient, Request};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadState {
    Queued,
    Running,
    Done,
    Failed,
    Cancelled,
}

pub struct Download {
    pub title: String,
    received: AtomicU64,
    /// 0 when the server sends no length.
    total: AtomicU64,
    state: AtomicU8,
    cancel: AtomicBool,
    error: Mutex<Option<String>>,
}

impl Download {
    fn new(title: &str) -> Self {
        Download {
            title: title.to_string(),
            received: AtomicU64::new(0),
            total: AtomicU64::new(0),
            state: AtomicU8::new(DownloadState::Queued as u8),
            cancel: AtomicBool::new(false),
            error: Mutex::new(None),
        }
    }

    pub fn progress(&self) -> f32 {
        let total = self.total.load(Ordering::Relaxed);
        if total == 0 {
            return 0.0;
        }
        (self.received.load(Ordering::Relaxed) as f64 / total as f64).min(1.0) as f32
    }

    pub fn received(&self) -> u64 {
        self.received.load(Ordering::Relaxed)
    }

    pub fn total(&self) -> u64 {
        self.total.load(Ordering::Relaxed)
    }

    pub fn error(&self) -> Option<String> {
        self.error.lock().unwrap().clone()
    }

    pub fn state(&self) -> DownloadState {
        match self.state.load(Ordering::Relaxed) {
            0 => DownloadState::Queued,
            1 => DownloadState::Running,
            2 => DownloadState::Done,
            3 => DownloadState::Failed,
            _ => DownloadState::Cancelled,
        }
    }

    fn set_state(&self, state: DownloadState) {
        self.state.store(state as u8, Ordering::Relaxed);
    }
}

type Notify = Arc<dyn Fn() + Send + Sync>;

struct Job {
    url: String,
    extension: String,
    download: Arc<Download>,
}

/// Background downloads keyed by stream/episode id, run one at a time: Xtream accounts allow
/// few connections, and a second one can get the account blocked while something is playing.
#[derive(Clone)]
pub struct Downloads {
    jobs: Arc<Mutex<BTreeMap<u32, Arc<Job>>>>,
    order: Arc<Mutex<Vec<u32>>>,
    slot: Arc<Mutex<()>>,
    client: HttpClient,
    db: Database,
    dir: PathBuf,
    notify: Notify,
}

impl Downloads {
    /// `notify` is called (from download threads) whenever progress or state changes.
    pub fn new(client: HttpClient, db: Database, dir: &Path, notify: impl Fn() + Send + Sync + 'static) -> Self {
        Downloads {
            jobs: Default::default(),
            order: Default::default(),
            slot: Default::default(),
            client,
            db,
            dir: dir.to_path_buf(),
            notify: Arc::new(notify),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn get(&self, id: u32) -> Option<Arc<Download>> {
        self.jobs.lock().unwrap().get(&id).map(|j| j.download.clone())
    }

    /// Downloads started this session, in the order they were added.
    pub fn list(&self) -> Vec<(u32, Arc<Download>)> {
        let jobs = self.jobs.lock().unwrap();
        self.order
            .lock()
            .unwrap()
            .iter()
            .filter_map(|id| jobs.get(id).map(|j| (*id, j.download.clone())))
            .collect()
    }

    pub fn is_active(&self, id: u32) -> bool {
        self.get(id)
            .is_some_and(|d| matches!(d.state(), DownloadState::Queued | DownloadState::Running))
    }

    pub fn running(&self) -> usize {
        self.jobs
            .lock()
            .unwrap()
            .values()
            .filter(|j| matches!(j.download.state(), DownloadState::Queued | DownloadState::Running))
            .count()
    }

    pub fn cancel(&self, id: u32) {
        if let Some(download) = self.get(id) {
            download.cancel.store(true, Ordering::Relaxed);
            if download.state() == DownloadState::Queued {
                download.set_state(DownloadState::Cancelled);
            }
        }
        (self.notify)();
    }

    /// Forgets a finished/failed/cancelled entry (the file of a finished one stays).
    pub fn dismiss(&self, id: u32) {
        if self.is_active(id) {
            return;
        }
        self.jobs.lock().unwrap().remove(&id);
        self.order.lock().unwrap().retain(|i| *i != id);
        (self.notify)();
    }

    /// Restarts a failed download; it resumes from the partial file when the server allows.
    pub fn retry(&self, id: u32) {
        let job = self.jobs.lock().unwrap().get(&id).cloned();
        if let Some(job) = job {
            self.start(id, job.url.clone(), &job.download.title, &job.extension);
        }
    }

    pub fn start(&self, id: u32, url: String, title: &str, extension: &str) {
        if self.is_active(id) {
            return;
        }
        let job = Arc::new(Job {
            url,
            extension: extension.to_string(),
            download: Arc::new(Download::new(title)),
        });
        self.jobs.lock().unwrap().insert(id, job.clone());
        {
            let mut order = self.order.lock().unwrap();
            order.retain(|i| *i != id);
            order.push(id);
        }
        (self.notify)();

        let this = self.clone();
        std::thread::spawn(move || {
            let _slot = this.slot.lock().unwrap_or_else(|e| e.into_inner());
            let download = &job.download;
            if download.cancel.load(Ordering::Relaxed) {
                download.set_state(DownloadState::Cancelled);
                (this.notify)();
                return;
            }
            download.set_state(DownloadState::Running);
            (this.notify)();
            let target = this.target_path(id, &download.title, &job.extension);
            match this.run(&job.url, &target, download) {
                Ok(()) => {
                    this.db.save_download(id, &target.to_string_lossy());
                    download.set_state(DownloadState::Done);
                    log::info!("[DOWNLOAD] Finished {}", target.display());
                }
                Err(_) if download.cancel.load(Ordering::Relaxed) => {
                    let _ = std::fs::remove_file(target.with_extension("part"));
                    download.set_state(DownloadState::Cancelled);
                    log::info!("[DOWNLOAD] Cancelled {}", target.display());
                }
                Err(err) => {
                    log::error!("[DOWNLOAD] Failed {}: {err}", target.display());
                    *download.error.lock().unwrap() = Some(err);
                    download.set_state(DownloadState::Failed);
                }
            }
            (this.notify)();
        });
    }

    fn target_path(&self, id: u32, title: &str, extension: &str) -> PathBuf {
        let extension = if extension.trim().is_empty() { "mp4" } else { extension.trim() };
        self.dir
            .join(format!("{} [{id}].{extension}", sanitize_file_name(title)))
    }

    /// Streams `url` into `<target>.part`, resuming a previous partial file when the server
    /// supports ranges, then renames it to `target`.
    fn run(&self, url: &str, target: &Path, download: &Download) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let partial = target.with_extension("part");
        let existing = std::fs::metadata(&partial).map(|m| m.len()).unwrap_or(0);

        let mut request = Request::get(url);
        if existing > 0 {
            request = request.header("Range", format!("bytes={existing}-"));
        }
        let request = request
            .redirect_policy(isahc::config::RedirectPolicy::Follow)
            .body(())
            .map_err(|e| e.to_string())?;
        let response = self.client.send(request).map_err(|e| e.to_string())?;
        let status = response.status();
        if status.as_u16() == 416 && existing > 0 {
            // The partial file is already complete.
            return std::fs::rename(&partial, target).map_err(|e| e.to_string());
        }
        if !status.is_success() {
            return Err(format!("HTTP {status}"));
        }
        let resumed = status.as_u16() == 206;
        let length = response.body().len().unwrap_or(0);
        let start = if resumed { existing } else { 0 };
        download.received.store(start, Ordering::Relaxed);
        download
            .total
            .store(if length > 0 { start + length } else { 0 }, Ordering::Relaxed);

        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(resumed)
            .truncate(!resumed)
            .open(&partial)
            .map_err(|e| e.to_string())?;
        let mut body = response.into_body();
        let mut buffer = vec![0u8; 256 * 1024];
        let mut last_reported = 0u64;
        loop {
            if download.cancel.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
            let n = match body.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => return Err(e.to_string()),
            };
            file.write_all(&buffer[..n]).map_err(|e| e.to_string())?;
            let received = download.received.fetch_add(n as u64, Ordering::Relaxed) + n as u64;
            if received - last_reported >= 2 * 1024 * 1024 {
                last_reported = received;
                (self.notify)();
            }
        }
        drop(file);
        std::fs::rename(&partial, target).map_err(|e| e.to_string())
    }
}

/// Keeps letters of any script (Arabic titles stay readable) and drops path separators etc.
pub fn sanitize_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || " -_.()".contains(c) { c } else { '_' })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "download".to_string()
    } else {
        trimmed.chars().take(120).collect()
    }
}

/// "1.4 GB", "820 MB".
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit >= 3 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}
