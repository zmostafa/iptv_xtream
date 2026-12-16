use super::PlayRequest;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// Plays in a separate `mpv` window. Used when the app is built without `embedded-player`,
/// or when the user picks the external player in settings.
pub struct ExternalPlayer {
    cache_dir: PathBuf,
    process: Option<Child>,
}

impl ExternalPlayer {
    pub fn new(cache_dir: &Path) -> Self {
        ExternalPlayer {
            cache_dir: cache_dir.to_path_buf(),
            process: None,
        }
    }

    pub fn play(&mut self, request: &PlayRequest) -> Result<(), String> {
        self.stop();

        if request.items.iter().any(|item| !super::is_safe_playback_target(&item.url)) {
            log::warn!("[PLAYER] Blocked unsafe or P2P/torrent playback URL in external player");
            return Err("Blocked unsafe or P2P/torrent stream URL.".into());
        }

        let playlist_path = self.cache_dir.join("playlist.m3u");
        let mut playlist = std::fs::File::create(&playlist_path).map_err(|e| e.to_string())?;
        for item in &request.items {
            writeln!(playlist, "{}", item.url).map_err(|e| e.to_string())?;
        }

        let child = Command::new("mpv")
            .arg(format!("--playlist={}", playlist_path.display()))
            .arg(format!("--playlist-start={}", request.start))
            .arg(format!("--title={}", request.title))
            .arg("--force-window=yes")
            .arg("--no-terminal")
            .arg("--no-ytdl")
            .arg(format!("--stream-lavf-o=protocol_whitelist={}", super::FFMPEG_PROTOCOL_WHITELIST))
            .arg("--resume-playback")
            .arg("--save-position-on-quit")
            .arg(format!(
                "--input-ipc-server={}",
                self.cache_dir.join("mpvsocket").display()
            ))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Could not start mpv ({e}). Is mpv installed and on PATH?"))?;
        self.process = Some(child);
        Ok(())
    }

    pub fn is_running(&mut self) -> bool {
        match &mut self.process {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            None => false,
        }
    }

    pub fn stop(&mut self) {
        if let Some(mut child) = self.process.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for ExternalPlayer {
    fn drop(&mut self) {
        self.stop();
    }
}
