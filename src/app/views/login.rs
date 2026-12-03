use crate::app::state::IPTVApp;
use egui::{Key, RichText, Ui};

pub fn show(app: &mut IPTVApp, ui: &mut Ui) {
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.18).max(20.0));
        ui.heading(RichText::new("IPTV Xtream").size(30.0));
        ui.weak("Sign in with the details from your IPTV provider");
        ui.add_space(24.0);

        egui::Frame::group(ui.style())
            .inner_margin(20.0)
            .corner_radius(10.0)
            .show(ui, |ui| {
                ui.set_width(380.0);
                egui::Grid::new("login")
                    .num_columns(2)
                    .spacing([12.0, 12.0])
                    .show(ui, |ui| {
                        ui.label("Server URL");
                        ui.add(
                            egui::TextEdit::singleline(&mut app.login_form.url)
                                .hint_text("http://example.com:8080")
                                .desired_width(260.0),
                        );
                        ui.end_row();
                        ui.label("Username");
                        ui.add(egui::TextEdit::singleline(&mut app.login_form.username).desired_width(260.0));
                        ui.end_row();
                        ui.label("Password");
                        ui.add(
                            egui::TextEdit::singleline(&mut app.login_form.password)
                                .password(true)
                                .desired_width(260.0),
                        );
                        ui.end_row();
                    });
                ui.add_space(12.0);

                let form = &app.login_form;
                let ready = !form.url.trim().is_empty() && !form.username.trim().is_empty() && !form.password.is_empty();
                let enabled = ready && app.busy.is_none();
                ui.horizontal(|ui| {
                    let clicked = ui
                        .add_enabled(enabled, egui::Button::new(RichText::new("Sign in").size(16.0)))
                        .clicked();
                    if clicked || enabled && ui.input(|i| i.key_pressed(Key::Enter)) {
                        let mut creds = app.login_form.clone();
                        creds.url = creds.url.trim().to_owned();
                        creds.username = creds.username.trim().to_owned();
                        app.login(creds, false);
                    }
                    if app.busy.is_some() {
                        ui.spinner();
                    }
                });
            });

        if app.has_content() {
            ui.add_space(12.0);
            if ui.link("Continue offline with cached content").clicked() {
                app.open_root(crate::app::state::AppView::Home);
            }
        }
    });
}
