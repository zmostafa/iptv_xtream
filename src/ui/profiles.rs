//! Settings → Profiles: several provider accounts, each with its own database.

use super::app::{App, Route};
use super::{Page, ProfileRow, Store};
use crate::api::{Credentials, Xtream};
use crate::pro::Feature;
use crate::profiles;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::rc::Rc;

const NEW_PROFILE: &str = "New profile";

impl App {
    pub fn refresh_profiles(&self) {
        let active = profiles::active(&self.db);
        let rows: Vec<ProfileRow> = profiles::list(&self.db)
            .into_iter()
            .map(|p| ProfileRow {
                id: p.id as i32,
                name: p.name.into(),
                active: p.id == active,
            })
            .collect();
        let others: Vec<ProfileRow> = rows.iter().filter(|r| !r.active).cloned().collect();
        let ui = self.ui();
        let store = ui.global::<Store>();
        store.set_profiles(ModelRc::new(VecModel::from(rows)));
        store.set_other_profiles(ModelRc::new(VecModel::from(others)));
    }

    pub fn add_profile(self: &Rc<Self>) {
        if !self.pro.borrow().allows(Feature::Profiles) {
            self.toast("More profiles are part of Xtream Pro. Add a licence in Settings → Xtream Pro.", true);
            return;
        }
        let id = profiles::add(&self.db, NEW_PROFILE);
        self.switch_profile(id);
    }

    pub fn remove_profile(&self, id: u32) {
        match profiles::remove(&self.db, id) {
            Ok(()) => self.toast("Profile removed.", false),
            Err(err) => self.toast(err, true),
        }
        self.refresh_profiles();
    }

    pub fn switch_profile(self: &Rc<Self>, id: u32) {
        if self.refreshing.get() {
            self.toast("Content is updating. Switch profiles when it's done.", true);
            return;
        }
        if self.sync.running() {
            self.toast("Syncing with your other devices. Try again in a moment.", true);
            return;
        }
        if self.downloads.running() > 0 {
            self.toast("Downloads are running. Wait for them to finish, or cancel them, before switching profiles.", true);
            return;
        }
        self.player.stop();
        if let Err(err) = profiles::switch(&self.db, id) {
            self.toast(err, true);
            return;
        }
        self.profile_switched();
    }

    /// Points everything at the newly active database, as if the app had just started.
    fn profile_switched(self: &Rc<Self>) {
        let creds = self.db.credentials();
        let api = Xtream::new(creds.clone());
        super::images::set_panel(api.clone());
        *self.api.borrow_mut() = api;
        self.fetched.borrow_mut().clear();
        *self.details.borrow_mut() = None;
        self.history.borrow_mut().clear();
        self.reload_addons();
        {
            let ui = self.ui();
            let store = ui.global::<Store>();
            store.set_login_url(creds.url.clone().into());
            store.set_login_user(creds.username.clone().into());
            store.set_login_pass(creds.password.clone().into());
            store.set_login_error("".into());
        }
        self.refresh_profiles();
        self.refresh_downloads();
        if !creds.url.is_empty() && !creds.username.is_empty() {
            *self.route.borrow_mut() = Route::Page(Page::Discover);
            self.content_changed();
            self.login(creds, true);
        } else {
            *self.route.borrow_mut() = Route::Page(Page::Login);
            self.content_changed();
        }
        let name = profiles::list(&self.db)
            .into_iter()
            .find(|p| p.id == profiles::active(&self.db))
            .map(|p| p.name)
            .unwrap_or_default();
        self.toast(format!("Switched to {name}"), false);
    }

    /// Names a new profile after the account that signed in to it.
    pub fn name_profile_after(&self, creds: &Credentials) {
        let id = profiles::active(&self.db);
        let current = profiles::list(&self.db).into_iter().find(|p| p.id == id);
        if current.is_some_and(|p| p.name == NEW_PROFILE || p.name == "Main") {
            profiles::rename(&self.db, id, &profiles::name_for(&creds.username, &creds.url));
            self.refresh_profiles();
        }
    }
}
