use crate::app::state::{IPTVApp, CACHE_DIR};
use egui::{RichText, Ui};

/// "2026-12-03" from a unix timestamp (civil-from-days, no time zone database needed).
fn format_date(unix: i64) -> String {
    let days = unix.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

fn open_in_file_manager(path: &std::path::Path) {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(target_os = "windows") {
        "explorer"
    } else {
        "xdg-open"
    };
    if let Err(err) = std::process::Command::new(opener).arg(path).spawn() {
        log::error!("Could not open {}: {err}", path.display());
    }
}

pub fn show(app: &mut IPTVApp, ui: &mut Ui) {
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.heading("Settings");
        ui.add_space(12.0);

        ui.label(RichText::new("Account").strong().size(16.0));
        egui::Grid::new("account").num_columns(2).spacing([24.0, 6.0]).show(ui, |ui| {
            ui.weak("Server");
            ui.label(app.api.credentials().base_url());
            ui.end_row();
            ui.weak("Username");
            ui.label(&app.api.credentials().username);
            ui.end_row();
            if let Some(account) = &app.account {
                ui.weak("Status");
                ui.label(&account.status);
                ui.end_row();
                ui.weak("Expires");
                let expiry = account
                    .exp_date
                    .as_deref()
                    .and_then(|d| d.trim().parse::<i64>().ok())
                    .map(format_date)
                    .unwrap_or_else(|| "Never".into());
                ui.label(expiry);
                ui.end_row();
                ui.weak("Connections");
                ui.label(format!("{} active of {} allowed", account.active_cons, account.max_connections));
                ui.end_row();
            }
            ui.weak("Content updated");
            ui.label(
                app.db
                    .last_refresh()
                    .map(|t| format_date(t as i64))
                    .unwrap_or_else(|| "Never".into()),
            );
            ui.end_row();
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(app.busy.is_none(), egui::Button::new("⟳ Update content")).clicked() {
                app.refresh_content();
            }
            if ui.button("Sign out").clicked() {
                app.logout();
            }
        });

        ui.add_space(20.0);
        ui.label(RichText::new("Player").strong().size(16.0));
        if app.video.has_embedded() {
            let mut external = app.use_external_player;
            if ui
                .checkbox(&mut external, "Play in a separate mpv window instead of inside the app")
                .changed()
            {
                app.use_external_player = external;
                app.db.save("use_external_player", &external);
            }
            ui.weak("In-app keys: Space pause · ←/→ seek 10s · ↑/↓ volume · M mute · F or double-click fullscreen · Esc back");
        } else {
            ui.weak("This build plays in an external mpv window (built without libmpv, or libmpv failed to load).");
        }

        ui.add_space(20.0);
        ui.label(RichText::new("Library").strong().size(16.0));
        ui.horizontal(|ui| {
            let downloads = std::path::Path::new(CACHE_DIR).join("downloads");
            if ui.button("📂 Open downloads folder").clicked() {
                let _ = std::fs::create_dir_all(&downloads);
                open_in_file_manager(&std::fs::canonicalize(&downloads).unwrap_or(downloads));
            }
            if ui.button("Clear recently watched").clicked() {
                app.db.clear_recently_watched();
                app.show_message("Recently watched cleared", false);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn formats_unix_dates() {
        assert_eq!(super::format_date(0), "1970-01-01");
        assert_eq!(super::format_date(1_764_720_000), "2025-12-03");
    }
}
