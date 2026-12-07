use crate::db::Database;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
    /// Recordings of live channels: when recording started and for how long it runs.
    recording: Option<(Instant, Duration)>,
}

impl Download {
    fn new(title: &str, recording: Option<Duration>) -> Self {
        Download {
            title: title.to_string(),
            received: AtomicU64::new(0),
            total: AtomicU64::new(0),
            state: AtomicU8::new(DownloadState::Queued as u8),
            cancel: AtomicBool::new(false),
            error: Mutex::new(None),
            recording: recording.map(|length| (Instant::now(), length)),
        }
    }

    /// For recordings: time recorded so far and the planned length.
    pub fn recording(&self) -> Option<(Duration, Duration)> {
        self.recording
            .map(|(started, length)| (started.elapsed().min(length), length))
    }

    pub fn progress(&self) -> f32 {
        if let Some((elapsed, length)) = self.recording() {
            return (elapsed.as_secs_f64() / length.as_secs_f64().max(1.0)).min(1.0) as f32;
        }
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
    client: reqwest::blocking::Client,
    db: Database,
    dir: PathBuf,
    notify: Notify,
}

impl Downloads {
    /// `notify` is called (from download threads) whenever progress or state changes.
    pub fn new(client: reqwest::blocking::Client, db: Database, dir: &Path, notify: impl Fn() + Send + Sync + 'static) -> Self {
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
        if let Some(job) = job.filter(|j| j.download.recording.is_none()) {
            self.start(id, job.url.clone(), &job.download.title, &job.extension);
        }
    }

    pub fn start(&self, id: u32, url: String, title: &str, extension: &str) {
        self.add(id, url, title, extension, None);
    }

    /// Records a live stream for `length` (stopping early keeps what was recorded). Unlike
    /// downloads it starts right away instead of queueing, so it needs a connection of its own.
    pub fn record(&self, id: u32, url: String, title: &str, length: Duration) {
        self.add(id, url, title, "ts", Some(length));
    }

    fn add(&self, id: u32, url: String, title: &str, extension: &str, recording: Option<Duration>) {
        if self.is_active(id) {
            return;
        }
        let job = Arc::new(Job {
            url,
            extension: extension.to_string(),
            download: Arc::new(Download::new(title, recording)),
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
            let _slot = match job.download.recording {
                Some(_) => None,
                None => Some(this.slot.lock().unwrap_or_else(|e| e.into_inner())),
            };
            let download = &job.download;
            if download.cancel.load(Ordering::Relaxed) {
                download.set_state(DownloadState::Cancelled);
                (this.notify)();
                return;
            }
            download.set_state(DownloadState::Running);
            (this.notify)();
            let target = this.target_path(id, &download.title, &job.extension);
            let result = match download.recording {
                Some((_, length)) => this.record_stream(&job.url, &target, download, length),
                None => this.run(&job.url, &target, download),
            };
            match result {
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

    /// Writes a live stream into `<target>.part` until `length` has passed or the recording is
    /// stopped, reconnecting when the stream drops, then renames it to `target`.
    fn record_stream(&self, url: &str, target: &Path, download: &Download, length: Duration) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let partial = target.with_extension("part");
        let result = self.record_into(url, &partial, download, length);
        if download.received() == 0 {
            let _ = std::fs::remove_file(&partial);
            return Err(result.err().unwrap_or_else(|| "Nothing was recorded".into()));
        }
        result?;
        std::fs::rename(&partial, target).map_err(|e| e.to_string())
    }

    fn record_into(&self, url: &str, partial: &Path, download: &Download, length: Duration) -> Result<(), String> {
        let mut file = std::fs::File::create(partial).map_err(|e| e.to_string())?;
        let deadline = Instant::now() + length;
        let mut buffer = vec![0u8; 256 * 1024];
        let mut last_reported = 0u64;
        let mut failures = 0;
        let stopped = || download.cancel.load(Ordering::Relaxed) || Instant::now() >= deadline;
        while !stopped() {
            let left = deadline.saturating_duration_since(Instant::now()) + Duration::from_secs(1);
            let mut body = match self.client.get(url).timeout(left).send() {
                Ok(response) if response.status().is_success() => response,
                Ok(response) => {
                    failures += 1;
                    if download.received() == 0 {
                        return Err(format!("HTTP {}", response.status()));
                    }
                    if failures >= 5 {
                        break;
                    }
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
                Err(err) => {
                    failures += 1;
                    if download.received() == 0 {
                        return Err(err.without_url().to_string());
                    }
                    if failures >= 5 {
                        break;
                    }
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
            };
            let mut got_data = false;
            while !stopped() {
                let n = match body.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                got_data = true;
                file.write_all(&buffer[..n]).map_err(|e| e.to_string())?;
                let received = download.received.fetch_add(n as u64, Ordering::Relaxed) + n as u64;
                if received - last_reported >= 1024 * 1024 {
                    last_reported = received;
                    (self.notify)();
                }
            }
            // The stream dropped: reconnect, gently, and give up if it keeps sending nothing.
            if !stopped() {
                failures = if got_data { 0 } else { failures + 1 };
                if failures >= 5 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(if got_data { 300 } else { 2000 }));
            }
        }
        Ok(())
    }

    /// Streams `url` into `<target>.part`, resuming a previous partial file when the server
    /// supports ranges, then renames it to `target`.
    fn run(&self, url: &str, target: &Path, download: &Download) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let partial = target.with_extension("part");
        let existing = std::fs::metadata(&partial).map(|m| m.len()).unwrap_or(0);

        let mut request = self.client.get(url);
        if existing > 0 {
            request = request.header("Range", format!("bytes={existing}-"));
        }
        let response = request.send().map_err(|e| e.without_url().to_string())?;
        let status = response.status();
        if status.as_u16() == 416 && existing > 0 {
            // The partial file is already complete.
            return std::fs::rename(&partial, target).map_err(|e| e.to_string());
        }
        if !status.is_success() {
            return Err(format!("HTTP {status}"));
        }
        let resumed = status.as_u16() == 206;
        let length = response.content_length().unwrap_or(0);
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
        let mut body = response;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    /// Serves `body` once on a local port. Honors a `Range: bytes=N-` header with a 206.
    fn serve_once(body: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut range_start = None;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                    range_start = v.trim().trim_end_matches('-').parse::<usize>().ok();
                }
            }
            let (status, payload) = match range_start {
                Some(start) => ("206 Partial Content", &body[start..]),
                None => ("200 OK", &body[..]),
            };
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            );
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(payload).unwrap();
        });
        format!("http://{addr}/video.mp4")
    }

    fn downloads_in(dir: &Path) -> Downloads {
        let db = Database::new(&dir.join("db"));
        let client = crate::api::download_client();
        Downloads::new(client, db, &dir.join("downloads"), || {})
    }

    fn scratch_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("xtream_dl_test_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn downloads_whole_file() {
        let body: Vec<u8> = (0..700_000u32).map(|i| (i % 251) as u8).collect();
        let url = serve_once(body.clone());
        let dir = scratch_dir("whole");
        let downloads = downloads_in(&dir);
        let target = dir.join("video.mp4");

        let download = Download::new("video", None);
        downloads.run(&url, &target, &download).unwrap();

        assert_eq!(std::fs::read(&target).unwrap(), body);
        assert!(!target.with_extension("part").exists());
        assert_eq!(download.received(), body.len() as u64);
        assert_eq!(download.total(), body.len() as u64);
    }

    #[test]
    fn resumes_from_partial_file() {
        let body: Vec<u8> = (0..300_000u32).map(|i| (i % 199) as u8).collect();
        let url = serve_once(body.clone());
        let dir = scratch_dir("resume");
        let downloads = downloads_in(&dir);
        let target = dir.join("video.mp4");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(target.with_extension("part"), &body[..100_000]).unwrap();

        let download = Download::new("video", None);
        downloads.run(&url, &target, &download).unwrap();

        assert_eq!(std::fs::read(&target).unwrap(), body);
        assert_eq!(download.total(), body.len() as u64);
    }

    /// A live stream that sends a little data, then drops the connection, again and again.
    fn serve_flaky_live() -> (String, Arc<AtomicU64>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let connections = Arc::new(AtomicU64::new(0));
        let counter = connections.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                counter.fetch_add(1, Ordering::Relaxed);
                std::thread::spawn(move || {
                    let mut request = [0u8; 1024];
                    let _ = stream.read(&mut request);
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: video/mp2t\r\nConnection: close\r\n\r\n");
                    for _ in 0..3 {
                        if stream.write_all(&[0x47; 188 * 10]).is_err() {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                });
            }
        });
        (format!("http://{addr}/live/1.ts"), connections)
    }

    #[test]
    fn failed_recording_leaves_no_file() {
        let dir = scratch_dir("record_fail");
        let downloads = downloads_in(&dir);
        let target = dir.join("channel.ts");
        let download = Download::new("channel", Some(Duration::from_secs(5)));
        let unreachable = "http://127.0.0.1:9/live/1.ts";
        assert!(downloads.record_stream(unreachable, &target, &download, Duration::from_secs(5)).is_err());
        assert!(!target.exists() && !target.with_extension("part").exists());
    }

    #[test]
    fn records_until_the_time_is_up_across_drops() {
        let (url, connections) = serve_flaky_live();
        let dir = scratch_dir("record");
        let downloads = downloads_in(&dir);
        let target = dir.join("channel.ts");
        let download = Download::new("channel", Some(Duration::from_millis(1500)));
        let started = Instant::now();
        downloads
            .record_stream(&url, &target, &download, Duration::from_millis(1500))
            .unwrap();
        assert!(started.elapsed() >= Duration::from_millis(1500));
        assert!(connections.load(Ordering::Relaxed) >= 2, "reconnects after a drop");
        let len = std::fs::metadata(&target).unwrap().len();
        assert!(len > 0 && len == download.received());
        assert!(!target.with_extension("part").exists());
        assert!((download.progress() - 1.0).abs() < 0.01);
    }
}