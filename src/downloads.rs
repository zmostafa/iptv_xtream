use crate::db::Database;
use isahc::HttpClient;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadState {
    Running,
    Done,
    Failed,
    Cancelled,
}

#[derive(Default)]
pub struct Download {
    /// Progress in 1/1000ths; stays 0 when the server sends no length.
    permille: AtomicU32,
    state: AtomicU8,
    cancel: AtomicBool,
}

impl Download {
    pub fn progress(&self) -> f32 {
        self.permille.load(Ordering::Relaxed) as f32 / 1000.0
    }

    pub fn state(&self) -> DownloadState {
        match self.state.load(Ordering::Relaxed) {
            0 => DownloadState::Running,
            1 => DownloadState::Done,
            2 => DownloadState::Failed,
            _ => DownloadState::Cancelled,
        }
    }

    fn set_state(&self, state: DownloadState) {
        self.state.store(state as u8, Ordering::Relaxed);
    }
}

type Notify = Arc<dyn Fn() + Send + Sync>;

/// Background downloads keyed by stream/episode id.
#[derive(Clone)]
pub struct Downloads {
    active: Arc<Mutex<HashMap<u32, Arc<Download>>>>,
    client: HttpClient,
    db: Database,
    dir: PathBuf,
    notify: Notify,
}

impl Downloads {
    /// `notify` is called (from download threads) whenever progress or state changes.
    pub fn new(client: HttpClient, db: Database, dir: &Path, notify: impl Fn() + Send + Sync + 'static) -> Self {
        Downloads {
            active: Default::default(),
            client,
            db,
            dir: dir.to_path_buf(),
            notify: Arc::new(notify),
        }
    }

    pub fn get(&self, id: u32) -> Option<Arc<Download>> {
        self.active.lock().unwrap().get(&id).cloned()
    }

    pub fn is_running(&self, id: u32) -> bool {
        self.get(id).is_some_and(|d| d.state() == DownloadState::Running)
    }

    pub fn running(&self) -> usize {
        self.active
            .lock()
            .unwrap()
            .values()
            .filter(|d| d.state() == DownloadState::Running)
            .count()
    }

    pub fn cancel(&self, id: u32) {
        if let Some(download) = self.get(id) {
            download.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn start(&self, id: u32, url: String, title: &str, extension: &str) {
        if self.is_running(id) {
            return;
        }
        let download = Arc::new(Download::default());
        self.active.lock().unwrap().insert(id, download.clone());

        let _ = std::fs::create_dir_all(&self.dir);
        let target = self
            .dir
            .join(format!("{} [{id}].{}", sanitize_file_name(title), extension));
        let this = self.clone();
        std::thread::spawn(move || {
            let result = this.run(&url, &target, &download);
            match result {
                Ok(()) => {
                    this.db.save_download(id, &target.to_string_lossy());
                    download.set_state(DownloadState::Done);
                    log::info!("[DOWNLOAD] Finished {}", target.display());
                }
                Err(err) if download.cancel.load(Ordering::Relaxed) => {
                    download.set_state(DownloadState::Cancelled);
                    log::info!("[DOWNLOAD] Cancelled {}: {err}", target.display());
                }
                Err(err) => {
                    download.set_state(DownloadState::Failed);
                    log::error!("[DOWNLOAD] Failed {}: {err}", target.display());
                }
            }
            if download.state() != DownloadState::Failed {
                this.active.lock().unwrap().remove(&id);
            }
            (this.notify)();
        });
    }

    fn run(&self, url: &str, target: &Path, download: &Download) -> Result<(), String> {
        let response = self.client.get(url).map_err(|e| e.to_string())?;
        if !response.status().is_success() {
            return Err(format!("HTTP {}", response.status()));
        }
        let total = response.body().len().unwrap_or(0);
        let mut body = response.into_body();

        let partial = target.with_extension("part");
        let mut file = std::fs::File::create(&partial).map_err(|e| e.to_string())?;
        let mut buffer = vec![0u8; 256 * 1024];
        let mut received: u64 = 0;
        let mut last_reported = 0;
        let result = loop {
            if download.cancel.load(Ordering::Relaxed) {
                break Err("cancelled".to_string());
            }
            let n = match body.read(&mut buffer) {
                Ok(0) => break Ok(()),
                Ok(n) => n,
                Err(e) => break Err(e.to_string()),
            };
            if let Err(e) = file.write_all(&buffer[..n]) {
                break Err(e.to_string());
            }
            received += n as u64;
            if total > 0 {
                let permille = (received * 1000 / total).min(1000) as u32;
                download.permille.store(permille, Ordering::Relaxed);
                if permille != last_reported {
                    last_reported = permille;
                    (self.notify)();
                }
            }
        };
        drop(file);
        match result {
            Ok(()) => std::fs::rename(&partial, target).map_err(|e| e.to_string()),
            Err(err) => {
                let _ = std::fs::remove_file(&partial);
                Err(err)
            }
        }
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
