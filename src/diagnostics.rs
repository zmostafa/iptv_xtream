//! Rolling debug log and crash reports, written to the app's data folder so issues on iPad or
//! desktop can be shared without attaching a debugger.

use crate::paths;
use chrono::Local;
use log::{Log, Metadata, Record};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const LOG_FILE: &str = "debug.log";
const CRASH_FILE: &str = "last-crash.txt";
const REPORT_FILE: &str = "xtream-diagnostics.txt";
const MAX_LOG_BYTES: u64 = 256 * 1024;
const KEEP_LOG_BYTES: usize = 128 * 1024;
const REPORT_TAIL_LINES: usize = 250;

static WRITE_LOCK: Mutex<()> = Mutex::new(());
static INITIALIZED: OnceLock<()> = OnceLock::new();

struct FileLogger {
    inner: env_logger::Logger,
}

impl Log for FileLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        self.inner.enabled(metadata)
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        self.inner.log(record);
        let line = format!(
            "{} [{}] {}: {}",
            timestamp(),
            record.level(),
            record.target(),
            record.args()
        );
        append_log_line(&paths::data_dir(), &line);
    }

    fn flush(&self) {
        self.inner.flush();
    }
}

/// Starts the file-backed logger and installs the panic hook. Safe to call more than once.
pub fn init() {
    INITIALIZED.get_or_init(|| {
        let inner = env_logger::Builder::from_env(
            env_logger::Env::default().default_filter_or("info,sled=warn,reqwest=warn"),
        )
        .build();
        let max_level = inner.filter();
        if log::set_boxed_logger(Box::new(FileLogger { inner })).is_ok() {
            log::set_max_level(max_level);
        }
        std::panic::set_hook(Box::new(|info| {
            let text = format!("{info}\n{}", std::backtrace::Backtrace::force_capture());
            record_crash(&text);
        }));
    });
}

fn timestamp() -> String {
    Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// Removes IPTV credentials from URLs before anything is written to disk or shared.
pub fn redact(text: &str) -> String {
    let mut out = text.to_string();
    for param in ["password=", "username="] {
        let mut start = 0;
        while let Some(pos) = out[start..].find(param) {
            let val_start = start + pos + param.len();
            let val_end = out[val_start..]
                .find(|c: char| matches!(c, '&' | ' ' | '\n' | '\r' | '"' | '\'' | ')'))
                .map(|i| val_start + i)
                .unwrap_or(out.len());
            out.replace_range(val_start..val_end, "***");
            start = val_start + 3;
        }
    }
    for segment in ["/live/", "/movie/", "/series/", "/timeshift/"] {
        let mut start = 0;
        while let Some(pos) = out[start..].find(segment) {
            let after = start + pos + segment.len();
            let rest = &out[after..];
            // Xtream stream URLs put `/<user>/<pass>/...` right after the kind segment.
            let mut slashes = rest.match_indices('/');
            if let (Some((s1, _)), Some((s2, _))) = (slashes.next(), slashes.next()) {
                let end = after + s2;
                if s1 > 0 && s2 > s1 + 1 && !rest[..s2].contains(char::is_whitespace) {
                    out.replace_range(after..end, "***/***");
                    start = after + 7;
                    continue;
                }
            }
            start = after;
        }
    }
    out
}

fn append_log_line(dir: &Path, raw: &str) {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = dir.join(LOG_FILE);
    let _ = fs::create_dir_all(dir);
    if fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > MAX_LOG_BYTES {
        if let Ok(bytes) = fs::read(&path) {
            let cut = bytes.len().saturating_sub(KEEP_LOG_BYTES);
            let start = bytes[cut..]
                .iter()
                .position(|&b| b == b'\n')
                .map(|i| cut + i + 1)
                .unwrap_or(cut);
            let _ = fs::write(&path, &bytes[start..]);
        }
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "{}", redact(raw));
    }
}

/// Appends a line from native platform code (such as `NativePlayer.m` on iOS).
pub fn record_native_line(line: &str) {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return;
    }
    let formatted = format!("{} [NATIVE] {}", timestamp(), trimmed);
    append_log_line(&paths::data_dir(), &formatted);
}

/// Records a panic, uncaught native exception, or fatal startup error.
pub fn record_crash(text: &str) {
    let dir = paths::data_dir();
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _ = fs::create_dir_all(&dir);
    let redacted = redact(text);
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(dir.join(CRASH_FILE)) {
        let _ = writeln!(file, "--- {} ---\n{}\n", timestamp(), redacted);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(dir.join(LOG_FILE)) {
        let _ = writeln!(file, "{} [CRASH] {}", timestamp(), redacted.lines().next().unwrap_or("crash"));
    }
}

/// `(has_crash_report, log_line_count)` for Settings → Diagnostics.
pub fn status() -> (bool, usize) {
    status_in(&paths::data_dir())
}

fn status_in(dir: &Path) -> (bool, usize) {
    let has_crash = fs::metadata(dir.join(CRASH_FILE)).map(|m| m.len() > 0).unwrap_or(false);
    let lines = fs::read_to_string(dir.join(LOG_FILE))
        .map(|s| s.lines().count())
        .unwrap_or(0);
    (has_crash, lines)
}

/// Writes a shareable diagnostic report (version, crash report if any, and recent debug log).
pub fn export_report() -> Result<PathBuf, String> {
    export_report_in(&paths::data_dir())
}

fn export_report_in(dir: &Path) -> Result<PathBuf, String> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let crash = fs::read_to_string(dir.join(CRASH_FILE)).unwrap_or_default();
    let log_text = fs::read_to_string(dir.join(LOG_FILE)).unwrap_or_default();
    let all_lines: Vec<&str> = log_text.lines().collect();
    let tail_start = all_lines.len().saturating_sub(REPORT_TAIL_LINES);
    let tail = all_lines[tail_start..].join("\n");

    let mut report = String::new();
    report.push_str(&format!(
        "Xtream v{} ({}/{})\nGenerated: {}\n\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        timestamp()
    ));
    report.push_str("=== Crash report ===\n");
    if crash.trim().is_empty() {
        report.push_str("(none)\n\n");
    } else {
        report.push_str(&redact(&crash));
        if !crash.ends_with('\n') {
            report.push('\n');
        }
        report.push('\n');
    }
    report.push_str(&format!("=== Debug log (last {} of {} lines) ===\n", all_lines.len() - tail_start, all_lines.len()));
    if tail.is_empty() {
        report.push_str("(empty)\n");
    } else {
        report.push_str(&redact(&tail));
        report.push('\n');
    }

    let out = dir.join(REPORT_FILE);
    fs::write(&out, report).map_err(|e| e.to_string())?;
    Ok(out)
}

/// Clears saved logs and crash reports.
pub fn clear() {
    clear_in(&paths::data_dir());
}

fn clear_in(dir: &Path) {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for name in [LOG_FILE, CRASH_FILE, REPORT_FILE] {
        let _ = fs::remove_file(dir.join(name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_query_and_stream_credentials() {
        let q = "GET http://host:8080/player_api.php?username=alice&password=secret123&action=get_vod";
        let r = redact(q);
        assert!(!r.contains("alice"), "{r}");
        assert!(!r.contains("secret123"), "{r}");
        assert!(r.contains("action=get_vod"), "{r}");

        let s = "opening http://host:8080/live/alice/secret123/456.ts failed";
        let rs = redact(s);
        assert!(!rs.contains("alice"), "{rs}");
        assert!(!rs.contains("secret123"), "{rs}");
        assert!(rs.contains("/live/***/***/456.ts"), "{rs}");
    }

    #[test]
    fn exports_and_clears_report() {
        let dir = std::env::temp_dir().join(format!("xtream-diag-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        append_log_line(&dir, "2026-12-10 [INFO] test: hello password=topsecret");
        fs::write(dir.join(CRASH_FILE), "panic at foo.rs:10").unwrap();

        let (has_crash, lines) = status_in(&dir);
        assert!(has_crash);
        assert_eq!(lines, 1);

        let path = export_report_in(&dir).unwrap();
        let report = fs::read_to_string(&path).unwrap();
        assert!(report.contains("panic at foo.rs:10"));
        assert!(report.contains("hello password=***"));
        assert!(!report.contains("topsecret"));

        clear_in(&dir);
        assert_eq!(status_in(&dir), (false, 0));
        let _ = fs::remove_dir_all(&dir);
    }
}
