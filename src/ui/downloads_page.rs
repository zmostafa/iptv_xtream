use super::app::{open_external, App};
use super::{DownloadRow, Store};
use crate::downloads::{format_size, DownloadState};
use crate::player::PlayRequest;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::collections::HashSet;
use std::rc::Rc;

pub struct DownloadEntry {
    id: u32,
    title: String,
    path: Option<String>,
}

/// "Movie Name [123].mkv" → "Movie Name".
fn title_from_path(path: &str) -> String {
    let stem = std::path::Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    match stem.rfind(" [") {
        Some(i) => stem[..i].to_string(),
        None => stem,
    }
}

/// 75 s → "1:15", 3725 s → "1:02:05".
fn duration_text(duration: std::time::Duration) -> String {
    let secs = duration.as_secs();
    match secs / 3600 {
        0 => format!("{}:{:02}", secs / 60, secs % 60),
        hours => format!("{hours}:{:02}:{:02}", secs / 60 % 60, secs % 60),
    }
}

impl App {
    pub fn downloads_changed(self: &Rc<Self>) {
        self.refresh_downloads();
        self.refresh_details_downloads();
    }

    pub fn refresh_downloads(&self) {
        let mut entries = Vec::new();
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        let mut active = 0;
        for (id, download) in self.downloads.list().into_iter().rev() {
            seen.insert(id);
            let (state, status) = match download.state() {
                DownloadState::Queued => {
                    active += 1;
                    (0, "Waiting for the current download to finish".to_string())
                }
                DownloadState::Running => {
                    active += 1;
                    let status = if let Some((elapsed, length)) = download.recording() {
                        format!(
                            "Recording  ·  {} of {}  ·  {}",
                            duration_text(elapsed),
                            duration_text(length),
                            format_size(download.received())
                        )
                    } else if download.total() > 0 {
                        format!(
                            "{:.0}%  ·  {} of {}",
                            download.progress() * 100.0,
                            format_size(download.received()),
                            format_size(download.total())
                        )
                    } else {
                        format_size(download.received())
                    };
                    (1, status)
                }
                DownloadState::Done => (2, "Downloaded".to_string()),
                DownloadState::Failed => (
                    3,
                    format!("Failed: {}", download.error().unwrap_or_else(|| "unknown error".into())),
                ),
                DownloadState::Cancelled => (4, "Cancelled".to_string()),
            };
            rows.push(DownloadRow {
                title: download.title.clone().into(),
                state,
                progress: download.progress(),
                status: status.into(),
            });
            entries.push(DownloadEntry {
                id,
                title: download.title.clone(),
                path: self.db.get_download_path(id),
            });
        }
        let mut saved = self.db.downloads();
        saved.sort_by(|a, b| a.1.cmp(&b.1));
        for (id, path) in saved {
            if seen.contains(&id) {
                continue;
            }
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            let title = title_from_path(&path);
            rows.push(DownloadRow {
                title: title.clone().into(),
                state: 2,
                progress: 1.0,
                status: format!("Downloaded  ·  {}", format_size(size)).into(),
            });
            entries.push(DownloadEntry {
                id,
                title,
                path: Some(path),
            });
        }
        *self.download_rows.borrow_mut() = entries;
        let ui = self.ui();
        let store = ui.global::<Store>();
        store.set_downloads(ModelRc::new(VecModel::from(rows)));
        store.set_active_downloads(active);
    }

    pub fn download_action(self: &Rc<Self>, index: usize, action: &str) {
        let Some((id, title, path)) = self
            .download_rows
            .borrow()
            .get(index)
            .map(|e| (e.id, e.title.clone(), e.path.clone()))
        else {
            return;
        };
        match action {
            "play" => {
                if let Some(path) = path {
                    self.play(PlayRequest::single(title, path, Some(id), false));
                }
            }
            "cancel" => self.downloads.cancel(id),
            "retry" => self.downloads.retry(id),
            "delete" => {
                self.db.remove_download(id);
                self.downloads.dismiss(id);
            }
            _ => {}
        }
        self.refresh_downloads();
    }

    pub fn open_downloads_folder(&self) {
        let dir = self.downloads.dir();
        let _ = std::fs::create_dir_all(dir);
        open_external(&dir.to_string_lossy());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(duration_text(std::time::Duration::from_secs(75)), "1:15");
        assert_eq!(duration_text(std::time::Duration::from_secs(3725)), "1:02:05");
    }
}
