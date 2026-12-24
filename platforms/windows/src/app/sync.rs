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
                let copied = clipboard::take_text();
                if let Some(text) = copied.clone().filter(|text| !text.trim().is_empty()) {
                    self.worker.send(Req::ClipForgetText { text });
                }
                let problem = sync::connect(&address, copied, &self.settings).err();
                crate::settings_win::sync_changed(problem.as_deref());
                return;
            }
            Message::SyncNow => sync::sync_now(),
            Message::Disconnect => sync::disconnect(),
            Message::Got(round, got) => {
                // What's still being changed in Settings comes first, through its own message, and
                // this again after it.
                if crate::settings_win::flush() {
                    self.send.post(WM_ORBIT_SYNC, util::box_for_post(Message::Got(round, got)), 0);
                    return;
                }
                // An earlier save that failed is made good first.
                if self.save_failed {
                    if !self.write_settings(&self.settings) {
                        sync::not_now();
                        crate::settings_win::sync_changed(None);
                        return;
                    }
                    self.save_failed = false;
                    sync::settings_saved(&self.settings);
                }
                if let Some(merge) = sync::got(round, got, &self.settings) {
                    if merge.settings != self.settings {
                        // Written before anything counts as taken in. When it can't be, as while a
                        // backup has the file open, nothing has changed and it's fetched again.
                        if self.visible || !self.write_settings(&merge.settings) {
                            sync::not_now();
                            crate::settings_win::sync_changed(None);
                            return;
                        }
                        sync::expect(&merge.settings);
                        self.apply_settings(merge.settings.clone());
                        self.reopen_settings();
                    }
                    sync::take_in(merge);
                }
            }
            Message::Sent(round, document, result) => sync::sent(round, &document, result),
        }
        crate::settings_win::sync_changed(None);
    }
}
