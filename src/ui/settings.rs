use super::app::App;
use super::runtime;
use super::{AddonRow, InfoRow, Store};
use crate::sync::RefreshSummary;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// "12 Mar 2027" from a unix timestamp.
pub fn format_date(secs: u64) -> String {
    // Days to civil date (Howard Hinnant's algorithm).
    let days = (secs / 86_400) as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let doe = days.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{day} {} {year}", MONTHS[(month - 1) as usize])
}

pub fn format_ago(secs: u64) -> String {
    let elapsed = now_secs().saturating_sub(secs);
    match elapsed {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", elapsed / 60),
        3600..=86_399 => format!("{} h ago", elapsed / 3600),
        _ => format!("{} days ago", elapsed / 86_400),
    }
}

fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split('/').next().unwrap_or(rest)
}

impl App {
    pub fn show_settings(&self) {
        let creds = self.db.credentials();
        let account = self.db.account_info();
        let mut rows = vec![
            InfoRow {
                label: "Server".into(),
                value: host(&creds.url).into(),
            },
            InfoRow {
                label: "Username".into(),
                value: creds.username.clone().into(),
            },
        ];
        if let Some(account) = account {
            if !account.status.is_empty() {
                rows.push(InfoRow {
                    label: "Status".into(),
                    value: account.status.clone().into(),
                });
            }
            if let Some(expiry) = account.exp_date.as_deref().and_then(|d| d.trim().parse::<u64>().ok()) {
                rows.push(InfoRow {
                    label: "Expires".into(),
                    value: format_date(expiry).into(),
                });
            }
            if account.max_connections > 0 {
                rows.push(InfoRow {
                    label: "Connections".into(),
                    value: format!("{} of {} in use", account.active_cons, account.max_connections).into(),
                });
            }
        }
        let counts: Option<RefreshSummary> = self.db.get("content_counts");
        let summary = match (counts, self.db.last_refresh()) {
            (Some(c), Some(at)) => format!(
                "{} channels, {} movies and {} series. Updated {}.",
                c.live,
                c.movies,
                c.series,
                format_ago(at)
            ),
            (None, Some(at)) => format!("Content updated {}.", format_ago(at)),
            _ => "Content has not been downloaded yet.".into(),
        };
        let ui = self.ui();
        let store = ui.global::<Store>();
        store.set_account_rows(ModelRc::new(VecModel::from(rows)));
        store.set_content_summary(summary.into());
        self.refresh_addon_rows();
        self.refresh_profiles();
        self.show_parental();
        self.show_pro();
        self.show_sync();
        self.show_auto_download();
        self.show_up_next();
        self.show_diagnostics();
    }

    pub fn show_diagnostics(&self) {
        let (has_crash, lines) = crate::diagnostics::status();
        let text = match (has_crash, lines) {
            (true, n) => format!("Crash report saved · {n} log lines (credentials are automatically redacted)."),
            (false, 0) => "No crashes or logs recorded yet.".into(),
            (false, n) => format!("No crashes recorded · {n} log lines (credentials are automatically redacted)."),
        };
        self.ui().global::<Store>().set_diagnostics_status(text.into());
    }

    pub fn diagnostics_share(&self) {
        match crate::diagnostics::export_report() {
            Ok(path) => {
                #[cfg(target_os = "ios")]
                crate::ios::share_file(&path);
                #[cfg(not(target_os = "ios"))]
                {
                    if let Some(dir) = path.parent() {
                        super::app::open_external(&dir.to_string_lossy());
                    }
                    self.toast(format!("Saved diagnostics to {}", path.display()), false);
                }
                self.show_diagnostics();
            }
            Err(err) => self.toast(format!("Could not export log: {err}"), true),
        }
    }

    pub fn diagnostics_clear(&self) {
        crate::diagnostics::clear();
        self.show_diagnostics();
        self.toast("Cleared debug logs and crash reports", false);
    }

    pub fn refresh_addon_rows(&self) {
        let rows: Vec<AddonRow> = self
            .addons
            .borrow()
            .iter()
            .map(|addon| {
                let mut resources: Vec<String> = addon
                    .manifest
                    .resources
                    .iter()
                    .map(|r| match r {
                        crate::stremio::Resource::Name(name) => name.clone(),
                        crate::stremio::Resource::Full { name, .. } => name.clone(),
                    })
                    .filter(|r| matches!(r.as_str(), "catalog" | "meta" | "stream" | "subtitles"))
                    .collect();
                resources.dedup();
                AddonRow {
                    name: addon.manifest.name.clone().into(),
                    description: addon.manifest.description.trim().into(),
                    kinds: SharedString::from(format!(
                        "{}  ·  {}",
                        resources.join(", "),
                        addon.manifest.types.join(", ")
                    )),
                    builtin: addon.manifest.id == "com.linvo.cinemeta",
                }
            })
            .collect();
        self.ui().global::<Store>().set_addons(ModelRc::new(VecModel::from(rows)));
    }

    pub fn add_addon(self: &Rc<Self>) {
        let ui = self.ui();
        let store = ui.global::<Store>();
        let input = store.get_addon_url().trim().to_string();
        if input.is_empty() {
            return;
        }
        store.set_addon_error("".into());
        store.set_addon_busy(true);
        let stremio = self.stremio.clone();
        let app = self.clone();
        runtime::spawn(async move { stremio.install(&input).await }, move |result| {
            let ui = app.ui();
            let store = ui.global::<Store>();
            store.set_addon_busy(false);
            match result {
                Ok(addon) => {
                    let name = addon.manifest.name.clone();
                    {
                        let mut addons = app.addons.borrow_mut();
                        match addons.iter_mut().find(|a| a.manifest.id == addon.manifest.id) {
                            Some(existing) => *existing = addon,
                            None => addons.push(addon),
                        }
                    }
                    app.db.save_addons(&app.addons.borrow());
                    app.reset_stremio_catalogs();
                    store.set_addon_url("".into());
                    app.refresh_addon_rows();
                    app.toast(format!("Added {name}"), false);
                }
                Err(err) => store.set_addon_error(format!("Could not add the addon: {err}").into()),
            }
        });
    }

    pub fn remove_addon(&self, index: usize) {
        {
            let mut addons = self.addons.borrow_mut();
            if addons.get(index).is_some_and(|a| a.manifest.id != "com.linvo.cinemeta") {
                addons.remove(index);
            }
        }
        self.db.save_addons(&self.addons.borrow());
        self.reset_stremio_catalogs();
        self.refresh_addon_rows();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(format_date(0), "1 Jan 1970");
        assert_eq!(format_date(1_709_251_200), "1 Mar 2024");
        assert_eq!(format_date(1_798_675_200), "31 Dec 2026");
    }
}
