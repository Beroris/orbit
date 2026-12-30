//! Sync: shares settings with the user's other devices through a server of their own. Off until
//! they connect it in Settings → Data with the server's address and a token for this device.
//!
//! What's shared, and what happens when two devices changed it, is `orbit_core::sync`'s. This part
//! talks to the server, which keeps one JSON document (`/v1/orbit/documents/settings`) and a
//! revision number that goes up with each write:
//!
//! 1. Every sync first gets the document and its revision.
//! 2. The launcher's thread merges this device's changes into it and takes in the rest.
//! 3. If that made a difference, the result is put back on condition that the revision is still
//!    the same. When another device got there first the server says 412, and it starts again at 1.
//!
//! A change is written to `sync.json` before anything is sent and forgotten only once the server
//! has it, so one made with no connection waits through a restart. The token is in
//! `sync-token.bin` with the address it's for, encrypted with DPAPI so only this Windows account can
//! read it. It's never in settings.json, an export or a log.

use crate::http::{self, Failure};
use crate::util::SendHwnd;
use orbit_core::Settings;
use orbit_core::sync::{self as shared, Document, Memory, Taken, Unreadable};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use windows::Win32::UI::WindowsAndMessaging::SetTimer;

pub const STATE_FILE: &str = "sync.json";
pub const TOKEN_FILE: &str = "sync-token.bin";

/// The first sync, a little after starting.
const FIRST_MS: u32 = 5_000;
/// After a change here, so that several in a row go together.
const CHANGED_MS: u32 = 2_000;
/// How often it looks for changes from other devices.
const LOOK_MS: u32 = 5 * 60 * 1000;
/// After a failure, when a change is waiting to be sent.
const RETRY_MS: u32 = 60 * 1000;
/// After the server turned the token down, which trying again rarely mends.
const REFUSED_MS: u32 = 60 * 60 * 1000;
/// While the launcher is open, a change from elsewhere waits: results don't move under the user.
const WAIT_MS: u32 = 5_000;
/// How many times in a row another device can get there first before Orbit pauses.
const MOST_ATTEMPTS: u32 = 5;
const ANSWER_WAIT_MS: u32 = 20_000;
const MOST_BYTES: usize = 1024 * 1024;

/// `sync.json`.
#[derive(Clone, Serialize, Deserialize)]
struct State {
    address: String,
    /// Which of the server's documents. Always "settings", except in a test.
    #[serde(default = "settings_document")]
    document: String,
    #[serde(default)]
    memory: Memory,
}

fn settings_document() -> String {
    "settings".into()
}

#[derive(Clone, Debug, PartialEq)]
enum Phase {
    /// Connected, and hasn't synced since Orbit started.
    Waiting,
    Syncing,
    /// The time by the user's clock.
    Synced(String),
    /// Nothing answered. It's tried again by itself.
    Offline,
    /// The server doesn't take this device's token.
    Refused,
    Failed(&'static str),
}

struct Sync {
    main: SendHwnd,
    dir: PathBuf,
    state: Option<State>,
    phase: Phase,
    /// The round under way. Answers to any other are dropped.
    round: u64,
    under_way: bool,
    attempts: u32,
    /// `sync.json` couldn't be written, as when a backup had it open. It's tried again before the
    /// next sync, so a change that's waiting doesn't stay in memory alone.
    unsaved: bool,
    /// `sync.json` is there and couldn't be opened. It's tried again before each sync.
    unread: bool,
    /// It has been read since, and what it says isn't put next to the settings yet.
    unresumed: bool,
}

thread_local! {
    static SYNC: RefCell<Option<Sync>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Sync) -> R) -> Option<R> {
    SYNC.with(|sync| sync.borrow_mut().as_mut().map(f))
}

/// What's posted to the main window as `WM_ORBIT_SYNC`.
pub enum Message {
    /// From Settings: the address typed there. The token is on the clipboard.
    Connect(String),
    SyncNow,
    Disconnect,
    /// From the network.
    Got(u64, Got),
    Sent(u64, Document, Result<(), Trouble>),
}

/// The document as it is on the server, and its revision. Revision 0 means there isn't one yet.
pub struct Got(Result<(Document, u64), Trouble>);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Trouble {
    Offline,
    Refused,
    /// Another device wrote first: the server's 412.
    Overtaken,
    Other(&'static str),
}

const NOT_A_SERVER: Trouble = Trouble::Other("That address didn't answer as a sync server does.");
const SERVER_PROBLEM: Trouble = Trouble::Other("The server had a problem. Orbit will try again.");
/// Without its notes, a crash could make old settings look like new changes.
const CANT_SAVE: Trouble = Trouble::Other("Couldn't save sync's own notes. Orbit will try again.");
const CANT_SAVE_SETTINGS: Trouble = Trouble::Other("Couldn't save your settings, so nothing was synced. Orbit will try again.");

// --- On the launcher's thread ----------------------------------------------------------------

/// `sync.json` is there, and another program has it to itself.
struct Unopened;

/// What's in `sync.json`, if it's for an address the token may go to: anyone could have changed it.
/// Nothing when there's no such file or it's no good, which isn't the same as not knowing.
fn read_state(dir: &Path) -> Result<Option<State>, Unopened> {
    let text = match crate::util::read_patiently(&dir.join(STATE_FILE)) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Unopened),
    };
    let state = serde_json::from_slice::<State>(&text).ok();
    Ok(state.filter(|state| shared::server_address(&state.address).as_deref() == Ok(&state.address)))
}

/// `defaults`, which stand in for settings that were missing or damaged, with what's shared as it
/// last was here. Otherwise they'd pass for changes, and be sent to every other device. Nothing when
/// `sync.json` can't be opened: the defaults mustn't be saved then.
pub fn restored(dir: &Path, defaults: &Settings) -> Option<Settings> {
    match read_state(dir) {
        Ok(Some(state)) => Some(state.memory.restored(defaults)),
        Ok(None) => Some(defaults.clone()),
        Err(Unopened) => None,
    }
}

/// Reads what's remembered and, if this device is connected, syncs a little later. `main` is
/// empty for a preview, which only looks.
pub fn start(main: SendHwnd, dir: &Path, settings: &Settings, preview: bool) {
    let read = read_state(dir);
    let unread = read.is_err();
    let state = read.ok().flatten().map(|state| State { memory: state.memory.resumed(settings), ..state });
    SYNC.with(|sync| *sync.borrow_mut() = Some(Sync { main, dir: dir.to_path_buf(), state, phase: Phase::Waiting, round: 0, under_way: false, attempts: 0, unsaved: false, unread, unresumed: false }));
    if !preview {
        // What was changed while Orbit wasn't running counts too.
        settings_saved(settings);
        with(|sync| {
            sync.save();
            sync.schedule(FIRST_MS);
        });
    }
}

/// The settings were saved: what's shared and has changed is remembered, and sent soon.
pub fn settings_saved(settings: &Settings) {
    with(|sync| {
        if sync.note(settings) {
            sync.schedule(CHANGED_MS);
        }
    });
}

/// The PC woke up, probably with changes to catch up on.
pub fn woke() {
    with(|sync| sync.schedule(FIRST_MS));
}

pub fn on_timer() {
    with(|sync| {
        // The next look, whatever comes of this one.
        sync.schedule(LOOK_MS);
        sync.begin();
    });
}

/// "Sync now": again at once, whatever happened last.
pub fn sync_now() {
    with(Sync::begin);
}

/// Connects this device. `copied` is the token, which the caller has taken off the clipboard.
pub fn connect(address: &str, copied: Option<String>, settings: &Settings) -> Result<(), String> {
    let address = shared::server_address(address)?;
    let copied = copied.unwrap_or_default();
    if copied.trim().is_empty() {
        return Err("Copy this device's token from your sync server first, then press Connect.".into());
    }
    let token = shared::device_token(&copied).ok_or("What's copied isn't a device token. Copy just the token, then press Connect.")?;
    if shared::has_token(&address, token) {
        return Err("Your token is in the address. Type the server's address there, then copy the token again and press Connect.".into());
    }
    let sealed = crate::util::protect(shared::sealed_token(&address, token).as_bytes(), true).ok_or("Windows couldn't encrypt the token.")?;
    with(|sync| {
        // It may well have changes in it that are waiting to be sent.
        if !sync.read_again() {
            return Err("Another program has sync's own notes open. Try again in a moment.".to_string());
        }
        crate::util::write_atomic(&sync.dir.join(TOKEN_FILE), &sealed).map_err(|_| "Couldn't save the token.".to_string())?;
        // A new token for the same server carries on: what's waiting to be sent still is.
        if sync.state.as_ref().is_none_or(|state| state.address != address) {
            let was = sync.state.replace(State { address, document: settings_document(), memory: Memory::on_connecting(settings) });
            if !sync.save() {
                // Not connected now, so not later either, when the file can be written again.
                sync.unsaved = false;
                if was.is_none() {
                    let _ = crate::util::remove_patiently(&sync.dir.join(TOKEN_FILE));
                }
                sync.state = was;
                return Err("Couldn't save the sync settings.".to_string());
            }
            sync.unresumed = false;
        }
        sync.abandon();
        sync.begin();
        Ok(())
    })
    .unwrap_or_else(|| Err("Orbit isn't ready yet. Try again in a moment.".into()))
}

/// Stops syncing here. The settings stay as they are, and so does the server's document. Left
/// behind, either file would have it connected again at the next start, so that isn't called done.
pub fn disconnect() -> Result<(), &'static str> {
    with(|sync| {
        sync.abandon();
        for file in [TOKEN_FILE, STATE_FILE] {
            if !crate::util::remove_patiently(&sync.dir.join(file)) {
                sync.phase = Phase::Waiting;
                sync.schedule(LOOK_MS);
                return Err("Couldn't delete the token or sync's notes. Try again in a moment.");
            }
        }
        sync.state = None;
        sync.phase = Phase::Waiting;
        Ok(())
    })
    .unwrap_or(Ok(()))
}

/// What to do with a fetched document.
pub struct Merge {
    pub taken: Taken,
    revision: u64,
}

/// The document arrived. `None` when there's nothing to take in: it failed, or the round is over.
pub fn got(round: u64, got: Got, settings: &Settings) -> Option<Merge> {
    with(|sync| {
        if round != sync.round {
            return None;
        }
        let (fetched, revision) = match got.0 {
            Ok(got) => got,
            Err(trouble) => {
                sync.failed(trouble);
                return None;
            }
        };
        sync.note(settings);
        Some(Merge { taken: sync.state.as_ref()?.memory.take_in(settings, &fetched), revision })
    })?
}

/// The caller can't take the settings in just now. What was fetched is dropped, and fetched again
/// a little later.
pub fn not_now() {
    with(|sync| {
        sync.abandon();
        sync.phase = Phase::Waiting;
        sync.schedule(WAIT_MS);
    });
}

/// The settings couldn't be written to their file, so nothing can be taken in.
pub fn cant_save_settings() {
    with(|sync| {
        if let Some(state) = sync.state.as_mut().filter(|_| !sync.unresumed) {
            state.memory.expect_nothing();
        }
        sync.failed(CANT_SAVE_SETTINGS);
        sync.schedule(RETRY_MS);
    });
}

/// The caller is about to write the settings of `merge` to their file. That's noted first, so that
/// if Orbit stops in between, they aren't taken for changes made here. False when it couldn't be,
/// and then the caller mustn't.
pub fn expect(merge: &Merge) -> bool {
    with(|sync| {
        let Some(state) = &mut sync.state else { return false };
        state.memory.expect(&merge.taken);
        if sync.save() {
            return true;
        }
        if let Some(state) = &mut sync.state {
            state.memory.expect_nothing();
        }
        sync.failed(CANT_SAVE);
        sync.schedule(RETRY_MS);
        false
    })
    .unwrap_or(false)
}

/// The settings are in their file as `merge` has them, and about to be used.
pub fn taken_in(merge: &Merge) {
    with(|sync| {
        if let Some(state) = &mut sync.state {
            state.memory = merge.taken.memory.clone();
        }
    });
}

/// Sends what the server doesn't have yet, after `taken_in`.
pub fn send(merge: Merge) {
    with(|sync| {
        if !merge.taken.is_news {
            sync.done();
            return;
        }
        if !sync.save() {
            sync.failed(CANT_SAVE);
            return;
        }
        let round = sync.round;
        sync.spawn(move |url, token| {
            let sent = put(url, token, &merge.taken.document, merge.revision);
            Message::Sent(round, merge.taken.document, sent)
        });
    });
}

/// The server answered what was sent.
pub fn sent(round: u64, document: &Document, result: Result<(), Trouble>) {
    with(|sync| {
        if round != sync.round {
            return;
        }
        match result {
            Ok(()) => {
                if let Some(state) = &mut sync.state {
                    state.memory.settled(document);
                }
                sync.done();
            }
            Err(Trouble::Overtaken) if sync.attempts < MOST_ATTEMPTS => {
                sync.under_way = false;
                sync.begin();
            }
            Err(trouble) => sync.failed(trouble),
        }
    });
}

impl Sync {
    fn schedule(&self, ms: u32) {
        if self.state.is_some() || self.unread {
            unsafe {
                SetTimer(Some(self.main.get()), crate::app::TIMER_SYNC, ms, None);
            }
        }
    }

    /// Reads `sync.json` if it couldn't be opened before. False when it still can't be.
    fn read_again(&mut self) -> bool {
        if self.unread {
            let Ok(state) = read_state(&self.dir) else { return false };
            self.unread = false;
            self.unresumed = state.is_some();
            self.state = state;
        }
        true
    }

    fn note(&mut self, settings: &Settings) -> bool {
        let Some(state) = &mut self.state else { return false };
        if std::mem::take(&mut self.unresumed) {
            state.memory = std::mem::take(&mut state.memory).resumed(settings);
        }
        let changed = state.memory.note(settings, now_ms());
        if changed {
            self.save();
        }
        changed
    }

    fn save(&mut self) -> bool {
        let Some(state) = &self.state else { return true };
        self.unsaved = !serde_json::to_vec_pretty(state).is_ok_and(|json| crate::util::write_atomic(&self.dir.join(STATE_FILE), &json).is_ok());
        !self.unsaved
    }

    fn save_if_owed(&mut self) {
        if self.unsaved {
            self.save();
        }
    }

    /// Whatever is under way no longer counts.
    fn abandon(&mut self) {
        self.round += 1;
        self.under_way = false;
        self.attempts = 0;
    }

    fn begin(&mut self) {
        if !self.read_again() {
            self.schedule(RETRY_MS);
            return;
        }
        if self.under_way || self.state.is_none() {
            return;
        }
        self.save_if_owed();
        if self.unsaved {
            self.failed(CANT_SAVE);
            self.schedule(RETRY_MS);
            return;
        }
        self.under_way = true;
        self.attempts += 1;
        self.round += 1;
        self.phase = Phase::Syncing;
        let round = self.round;
        self.spawn(move |url, token| Message::Got(round, Got(get(url, token))));
    }

    /// Runs `work` on a thread of its own with the document's address and the token, and posts
    /// what it gives.
    fn spawn(&mut self, work: impl FnOnce(&str, &str) -> Message + Send + 'static) {
        let Some(state) = &self.state else { return };
        let url = format!("{}/v1/orbit/documents/{}", state.address, state.document);
        let Some(token) = read_token(&self.dir, &state.address) else {
            self.failed(Trouble::Refused);
            return;
        };
        let main = self.main;
        let started = std::thread::Builder::new().name("orbit-sync".into()).spawn(move || {
            let message = work(&url, &token);
            main.post(crate::app::WM_ORBIT_SYNC, crate::util::box_for_post(message), 0);
        });
        if started.is_err() {
            self.failed(SERVER_PROBLEM);
        }
    }

    fn done(&mut self) {
        self.under_way = false;
        self.attempts = 0;
        self.phase = Phase::Synced(crate::util::local_date_time().1);
        self.save();
        // Something may have changed here while this was on its way.
        let waiting = self.state.as_ref().is_some_and(|state| state.memory.waiting() > 0);
        self.schedule(match () {
            _ if waiting => CHANGED_MS,
            _ if self.unsaved => RETRY_MS,
            _ => LOOK_MS,
        });
    }

    fn failed(&mut self, trouble: Trouble) {
        self.save_if_owed();
        self.under_way = false;
        self.attempts = 0;
        self.phase = match trouble {
            Trouble::Offline => Phase::Offline,
            Trouble::Refused => Phase::Refused,
            // Several devices writing at once. The next try sorts it out.
            Trouble::Overtaken => Phase::Waiting,
            Trouble::Other(why) => Phase::Failed(why),
        };
        let waiting = self.state.as_ref().is_some_and(|state| state.memory.waiting() > 0);
        self.schedule(match trouble {
            Trouble::Refused => REFUSED_MS,
            _ if waiting => RETRY_MS,
            _ => LOOK_MS,
        });
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64)
}

fn read_token(dir: &Path, address: &str) -> Option<String> {
    let sealed = std::fs::read(dir.join(TOKEN_FILE)).ok()?;
    let kept = String::from_utf8(crate::util::protect(&sealed, false)?).ok()?;
    shared::opened_token(&kept, address).map(str::to_string)
}

// --- What Settings shows -----------------------------------------------------------------------

/// The server's address, or nothing when this device isn't connected.
pub fn address() -> Option<String> {
    with(|sync| sync.state.as_ref().map(|state| state.address.clone())).flatten()
}

/// A line for Settings, its button's label, and whether that can be pressed.
pub fn row() -> (String, &'static str, bool) {
    let state = with(|sync| sync.state.as_ref().map(|state| (sync.phase.clone(), state.memory.waiting()))).flatten();
    let Some((phase, waiting)) = state else {
        if with(|sync| sync.unread).unwrap_or(false) {
            return ("Another program has sync's own notes open. Orbit will try again.".into(), "Try again", true);
        }
        return ("Off. Copy this device's token, then press Connect.".into(), "Connect", true);
    };
    match phase {
        Phase::Waiting => ("On. Syncs in a moment.".into(), "Sync now", true),
        Phase::Syncing => ("Syncing\u{2026}".into(), "Syncing\u{2026}", false),
        Phase::Synced(at) => (format!("On. Last synced at {at}."), "Sync now", true),
        Phase::Offline if waiting > 0 => ("Can't reach the server. Your changes wait here.".into(), "Try again", true),
        Phase::Offline => ("Can't reach the server.".into(), "Try again", true),
        Phase::Refused => ("The token wasn't accepted. Copy a new one.".into(), "Connect", true),
        Phase::Failed(why) => (why.into(), "Try again", true),
    }
}

/// Whether the row's button connects with a copied token, rather than syncing.
pub fn wants_token() -> bool {
    row().1 == "Connect"
}

// --- The server --------------------------------------------------------------------------------

const REVISION: &str = "Sync-Revision";

fn trouble(failure: Failure) -> Trouble {
    match failure {
        Failure::Unreachable => Trouble::Offline,
        Failure::BadAddress | Failure::TooBig => NOT_A_SERVER,
    }
}

/// What any request can come back with that isn't an answer to it.
fn status_trouble(status: u32) -> Trouble {
    match status {
        401 | 403 => Trouble::Refused,
        412 => Trouble::Overtaken,
        413 => Trouble::Other("These settings are too big for the server."),
        // The server is down behind its proxy or tunnel, which is as good as offline.
        502..=504 | 520..=530 => Trouble::Offline,
        429 | 500..=599 => SERVER_PROBLEM,
        _ => NOT_A_SERVER,
    }
}

fn get(url: &str, token: &str) -> Result<(Document, u64), Trouble> {
    let headers = [format!("Authorization: Bearer {token}")];
    let (answer, revision) = http::request_with_header("GET", url, &headers, None, ANSWER_WAIT_MS, MOST_BYTES, REVISION).map_err(trouble)?;
    match answer.status {
        200 => {
            let revision = revision.and_then(|text| text.trim().parse().ok()).filter(|revision| *revision > 0).ok_or(NOT_A_SERVER)?;
            match Document::parse(&answer.body) {
                Ok(document) => Ok((document, revision)),
                Err(Unreadable::Newer) => Err(Trouble::Other("A newer Orbit wrote these settings. Update this one.")),
                Err(Unreadable::Damaged) => Err(Trouble::Other("The server's copy isn't one Orbit can read.")),
            }
        }
        // Only the server's own words mean there's no document yet. Any website can say 404.
        404 if error_code(&answer.body).as_deref() == Some("document_not_found") => Ok((Document::default(), 0)),
        status => Err(status_trouble(status)),
    }
}

fn error_code(body: &[u8]) -> Option<String> {
    serde_json::from_slice::<serde_json::Value>(body).ok()?.get("error")?.as_str().map(str::to_string)
}

fn put(url: &str, token: &str, document: &Document, revision: u64) -> Result<(), Trouble> {
    let headers = [format!("Authorization: Bearer {token}"), "Content-Type: application/json".into(), format!("If-Sync-Revision: {revision}")];
    let (answer, _) = http::request_with_header("PUT", url, &headers, Some(document.to_json().as_bytes()), ANSWER_WAIT_MS, MOST_BYTES, REVISION).map_err(trouble)?;
    match answer.status {
        201 | 204 => Ok(()),
        status => Err(status_trouble(status)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// Answers one request with `answer` and gives back what was asked.
    fn once(answer: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1/orbit/documents/settings", listener.local_addr().unwrap());
        let asked = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let text = String::from_utf8_lossy(&request).into_owned();
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let length = head.lines().find_map(|line| line.to_lowercase().strip_prefix("content-length:").map(|n| n.trim().parse::<usize>().unwrap()));
                    if body.len() >= length.unwrap_or(0) {
                        break;
                    }
                }
                let read = stream.read(&mut chunk).unwrap();
                request.extend_from_slice(&chunk[..read]);
            }
            stream.write_all(answer.as_bytes()).unwrap();
            String::from_utf8(request).unwrap()
        });
        (url, asked)
    }

    #[test]
    fn a_document_is_read_with_its_revision() {
        let (url, asked) = once("HTTP/1.1 200 OK\r\nSync-Revision: 7\r\nContent-Length: 39\r\nConnection: close\r\n\r\n{\"schema\":2,\"entries\":{},\"changed\":{}}\n");
        assert_eq!(get(&url, "a-token"), Ok((Document::default(), 7)));
        let asked = asked.join().unwrap();
        assert!(asked.starts_with("GET /v1/orbit/documents/settings HTTP/1.1\r\n"), "{asked}");
        assert!(asked.contains("Authorization: Bearer a-token\r\n"), "{asked}");
    }

    #[test]
    fn only_the_servers_own_word_means_there_is_no_document_yet() {
        let (url, _) = once("HTTP/1.1 404 Not Found\r\nContent-Length: 30\r\nConnection: close\r\n\r\n{\"error\":\"document_not_found\"}");
        assert_eq!(get(&url, "t"), Ok((Document::default(), 0)));
        let (url, _) = once("HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nNot Found");
        assert_eq!(get(&url, "t"), Err(NOT_A_SERVER));
        // A page that answers everything isn't one either.
        let (url, _) = once("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
        assert_eq!(get(&url, "t"), Err(NOT_A_SERVER));
    }

    #[test]
    fn a_write_says_which_revision_it_replaces() {
        let (url, asked) = once("HTTP/1.1 204 No Content\r\nSync-Revision: 5\r\nConnection: close\r\n\r\n");
        assert_eq!(put(&url, "a-token", &Document::default(), 4), Ok(()));
        let asked = asked.join().unwrap();
        assert!(asked.starts_with("PUT "), "{asked}");
        for header in ["If-Sync-Revision: 4\r\n", "Content-Type: application/json\r\n", "Authorization: Bearer a-token\r\n"] {
            assert!(asked.contains(header), "{header} in {asked}");
        }
        assert!(asked.ends_with(&Document::default().to_json()), "{asked}");
    }

    #[test]
    fn what_went_wrong_is_told_apart() {
        let (url, _) = once("HTTP/1.1 412 Precondition Failed\r\nSync-Revision: 9\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        assert_eq!(put(&url, "t", &Document::default(), 4), Err(Trouble::Overtaken));
        let (url, _) = once("HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Bearer\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        assert_eq!(get(&url, "t"), Err(Trouble::Refused));
        let (url, _) = once("HTTP/1.1 530 Origin Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        assert_eq!(get(&url, "t"), Err(Trouble::Offline));
        assert_eq!(get("http://127.0.0.1:1/v1/orbit/documents/settings", "t"), Err(Trouble::Offline));
    }

    #[test]
    fn a_redirect_is_not_followed_with_the_token() {
        let (url, _) = once("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/elsewhere\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        assert_eq!(get(&url, "t"), Err(NOT_A_SERVER));
    }

    /// As another program does that has a file to itself.
    fn hold(path: &Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().read(true).share_mode(0).open(path).unwrap()
    }

    #[test]
    fn notes_that_cant_be_opened_are_read_later_and_lose_nothing() {
        let dir = std::env::temp_dir().join(format!("orbit-sync-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let address = "https://sync.example.com";
        let mut settings = Settings::default();
        let mut memory = Memory::on_connecting(&settings);
        settings.launcher.glass = !settings.launcher.glass;
        assert!(memory.note(&settings, 500));
        std::fs::write(dir.join(STATE_FILE), serde_json::to_vec(&State { address: address.into(), document: settings_document(), memory }).unwrap()).unwrap();
        let held = hold(&dir.join(STATE_FILE));
        start(SendHwnd::new(windows::Win32::Foundation::HWND::default()), &dir, &settings, true);
        assert!(super::address().is_none() && !wants_token() && row().0.contains("notes"));
        assert!(connect(address, Some("aB3_-".repeat(9)), &settings).is_err(), "that would forget what's waiting");
        assert!(!dir.join(TOKEN_FILE).exists());
        drop(held);
        settings.launcher.max_visible_rows = 5;
        assert_eq!(with(Sync::read_again), Some(true));
        assert_eq!(super::address().as_deref(), Some(address));
        settings_saved(&settings);
        assert_eq!(with(|sync| sync.state.as_ref().unwrap().memory.waiting()), Some(2), "the change from before, and the one since");
        SYNC.with(|sync| sync.borrow_mut().take());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_that_were_lost_come_back_from_what_sync_remembers() {
        let dir = std::env::temp_dir().join(format!("orbit-sync-restored-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut settings = Settings::default();
        settings.launcher.glass = !settings.launcher.glass;
        let keep = |address: &str| {
            let state = State { address: address.into(), document: settings_document(), memory: Memory::on_connecting(&settings) };
            std::fs::write(dir.join(STATE_FILE), serde_json::to_vec(&state).unwrap()).unwrap();
        };
        let restored = |dir: &Path| restored(dir, &Settings::default());
        assert_eq!(restored(&dir), Some(Settings::default()), "with no sync there's nothing to go by");
        keep("https://sync.example.com");
        assert_eq!(restored(&dir), Some(settings.clone()));
        let held = hold(&dir.join(STATE_FILE));
        assert_eq!(restored(&dir), None, "what it says isn't known");
        drop(held);
        keep("http://sync.example.com");
        assert!(read_state(&dir).is_ok_and(|state| state.is_none()), "an address the token mustn't go to isn't used");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_token_is_kept_encrypted() {
        let dir = std::env::temp_dir().join(format!("orbit-sync-token-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let token = "a-device-token-that-is-long-enough";
        let kept = shared::sealed_token("https://sync.example.com", token);
        std::fs::write(dir.join(TOKEN_FILE), crate::util::protect(kept.as_bytes(), true).unwrap()).unwrap();
        assert_eq!(read_token(&dir, "https://sync.example.com").as_deref(), Some(token));
        assert_eq!(read_token(&dir, "https://old.example.com"), None, "it's for no other server");
        let kept = std::fs::read(dir.join(TOKEN_FILE)).unwrap();
        assert!(!kept.windows(8).any(|part| part == &token.as_bytes()[..8]));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
