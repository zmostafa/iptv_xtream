//! Settings → Parental lock.

use super::app::App;
use super::Store;
use crate::parental;
use crate::pro::Feature;
use slint::ComponentHandle;
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Wrong PINs allowed before entry pauses, so a 4-digit PIN can't be brute-forced quickly.
const FREE_ATTEMPTS: u32 = 5;
const PAUSE: Duration = Duration::from_secs(60);

#[derive(Default)]
pub struct ParentalState {
    /// Unlocked with the PIN until the app closes (or "Lock now").
    unlocked: Cell<bool>,
    failures: Cell<u32>,
    paused_until: Cell<Option<Instant>>,
}

impl App {
    /// Hides locked content everywhere, or shows it again once unlocked.
    pub fn apply_parental_filter(&self) {
        let locked = parental::has_pin(&self.db) && !self.parental.unlocked.get();
        self.db.set_filter(locked.then(|| parental::build_filter(&self.db)));
    }

    pub fn show_parental(&self) {
        let has_pin = parental::has_pin(&self.db);
        let unlocked = self.parental.unlocked.get();
        let status = match (has_pin, unlocked) {
            (false, _) => "Set a PIN to hide adult categories (and any you choose) from every list until the PIN is entered.",
            (true, false) => "Locked: adult and chosen categories are hidden. Enter the PIN to show them.",
            (true, true) => "Unlocked until the app closes.",
        };
        let ui = self.ui();
        let store = ui.global::<Store>();
        store.set_parental_has_pin(has_pin);
        store.set_parental_unlocked(unlocked);
        store.set_parental_status(status.into());
        store.set_parental_words(parental::words(&self.db).join(", ").into());
    }

    fn take_pin(&self) -> String {
        let ui = self.ui();
        let store = ui.global::<Store>();
        let pin = store.get_parental_pin_input().trim().to_string();
        store.set_parental_pin_input("".into());
        store.set_parental_error("".into());
        pin
    }

    fn parental_error(&self, text: &str) {
        self.ui().global::<Store>().set_parental_error(text.into());
    }

    fn lock_changed(self: &Rc<Self>) {
        self.content_changed();
        self.show_parental();
    }

    pub fn parental_set_pin(self: &Rc<Self>) {
        let pin = self.take_pin();
        if !self.pro.borrow().allows(Feature::ParentalLock) {
            self.parental_error("The parental lock is part of Xtream Pro. Add a licence below.");
            return;
        }
        match parental::set_pin(&self.db, &pin) {
            Ok(()) => {
                self.parental.unlocked.set(false);
                self.toast("Parental lock is on.", false);
                self.lock_changed();
            }
            Err(err) => self.parental_error(&err),
        }
    }

    pub fn parental_unlock(self: &Rc<Self>) {
        let pin = self.take_pin();
        if let Some(until) = self.parental.paused_until.get() {
            let left = until.saturating_duration_since(Instant::now());
            if !left.is_zero() {
                self.parental_error(&format!("Too many wrong PINs. Try again in {} seconds.", left.as_secs() + 1));
                return;
            }
        }
        if parental::check_pin(&self.db, &pin) {
            self.parental.failures.set(0);
            self.parental.unlocked.set(true);
            self.lock_changed();
        } else {
            let failures = self.parental.failures.get() + 1;
            self.parental.failures.set(failures);
            if failures >= FREE_ATTEMPTS {
                self.parental.paused_until.set(Some(Instant::now() + PAUSE));
                self.parental_error(&format!("Wrong PIN. Try again in {} seconds.", PAUSE.as_secs()));
            } else {
                self.parental_error("Wrong PIN.");
            }
        }
    }

    pub fn parental_lock(self: &Rc<Self>) {
        self.parental.unlocked.set(false);
        self.lock_changed();
    }

    pub fn parental_remove_pin(self: &Rc<Self>) {
        if !self.parental.unlocked.get() {
            return;
        }
        parental::clear_pin(&self.db);
        self.parental.unlocked.set(false);
        self.toast("Parental lock removed.", false);
        self.lock_changed();
    }

    pub fn parental_save_words(self: &Rc<Self>) {
        if parental::has_pin(&self.db) && !self.parental.unlocked.get() {
            return;
        }
        let words = self.ui().global::<Store>().get_parental_words().to_string();
        parental::set_words(&self.db, &words);
        self.toast("Saved.", false);
        self.lock_changed();
    }
}
