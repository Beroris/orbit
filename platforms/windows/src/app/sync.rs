//! The launcher's side of sync (`crate::sync`): the settings are changed here and nowhere else.

use super::*;
use crate::sync::{self, Message};

impl App {
    pub(super) fn on_sync(&mut self, message: Message) {
        if self.exiting {
            return;
        }
        match message {
            Message::Connect(address) => {
                // Read here, as AI's key is: this thread owns the clipboard. It's then cleared from
                // it and from Orbit's clipboard history. A wrong address leaves it there.
                if let Err(why) = orbit_core::sync::server_address(&address) {
                    crate::settings_win::sync_changed(Some(why));
                    return;
                }
                // What's in memory alone would look like it had been synced.
                if self.save_failed && !self.save_again() {
                    crate::settings_win::sync_changed(Some("Couldn't save your settings, so Orbit can't sync them yet. Try again in a moment."));
                    return;
                }
                let copied = clipboard::take_text();
                if let Some(text) = copied.clone().filter(|text| !text.trim().is_empty()) {
                    self.worker.send(Req::ClipForgetText { text });
                }
                let problem = sync::connect(&address, copied, &self.settings).err();
                crate::settings_win::sync_changed(problem.as_deref());
                return;
            }
            Message::SyncNow => sync::sync_now(),
            Message::Disconnect => {
                let problem = sync::disconnect().err();
                crate::settings_win::sync_changed(problem);
                return;
            }
            Message::Got(round, got) => {
                // What's still being changed in Settings comes first, through its own message, and
                // this again after it.
                if crate::settings_win::flush() {
                    self.send.post(WM_ORBIT_SYNC, util::box_for_post(Message::Got(round, got)), 0);
                    return;
                }
                // An earlier save that failed is made good first.
                if self.save_failed && !self.save_again() {
                    sync::cant_save_settings();
                    crate::settings_win::sync_changed(None);
                    return;
                }
                if let Some(merge) = sync::got(round, got, &self.settings) {
                    let is_new = merge.taken.settings != self.settings;
                    if is_new && self.visible {
                        sync::not_now();
                        crate::settings_win::sync_changed(None);
                        return;
                    }
                    // Written before anything counts as taken in. When it can't be, as while a
                    // backup has the file open, nothing has changed and it's fetched again.
                    if is_new && !sync::expect(&merge) {
                        crate::settings_win::sync_changed(None);
                        return;
                    }
                    if is_new && !self.write_settings(&merge.taken.settings) {
                        sync::cant_save_settings();
                        crate::settings_win::sync_changed(None);
                        return;
                    }
                    sync::taken_in(&merge);
                    if is_new {
                        self.apply_settings(merge.taken.settings.clone());
                        self.reopen_settings();
                    }
                    sync::send(merge);
                }
            }
            Message::Sent(round, document, result) => sync::sent(round, &document, result),
        }
        crate::settings_win::sync_changed(None);
    }

    /// Makes good an earlier save that failed.
    fn save_again(&mut self) -> bool {
        if !self.write_settings(&self.settings) {
            return false;
        }
        self.save_failed = false;
        sync::settings_saved(&self.settings);
        true
    }
}
