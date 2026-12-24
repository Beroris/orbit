//! Settings shared between devices through one small JSON document on a server of the user's own.
//!
//! The document holds one entry for each setting that isn't at its default, and when each was last
//! changed. Two devices that changed different settings both keep their change. When both changed
//! the same one, the later change wins, on every device. Talking to the server is the platform's
//! part: this module decides what the document says.
//!
//! Only what [`SCALARS`] and [`Kind`] name is shared. Everything else belongs to one device: its
//! shortcuts and keyboard hooks, its screen, clipboard history (where a shorter limit deletes
//! things), custom commands and extensions (which run programs), and what was agreed to there.

use crate::settings::{QuickLink, Settings};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

pub const SCHEMA: u32 = 1;

/// Settings by path, `launcher.glass` or `links/<id>`, that aren't at their default. A default
/// that was taken away, such as the first quicklink, is there as null.
pub type Entries = BTreeMap<String, Value>;
/// When each entry was last changed, in milliseconds since 1970.
pub type Stamps = BTreeMap<String, u64>;

/// The time of what was set before the device was connected: any change made since is later.
pub const BEFORE_CONNECTING: u64 = 1;

/// Settings shared as one value each, by their place in settings.json.
const SCALARS: &[&str] = &[
    "appearance",
    "icon_style",
    "fetch_link_icons",
    "fetch_exchange_rates",
    "fetch_weather",
    "pinned",
    "emoji.pinned",
    "launcher.preserve_query",
    "launcher.max_visible_rows",
    "launcher.focus_running_app",
    "launcher.hotkey_toggles_app",
    "launcher.keyboard",
    "launcher.favorites_only",
    "launcher.glass",
    "launcher.fit_results",
    "launcher.animate",
    "launcher.excluded_apps",
    "launcher.pass_through_in_games",
    "launcher.copy_formatted",
    "launcher.scope_tabs",
    "launcher.click",
    "launcher.widgets",
    "launcher.show_widgets",
];

/// Collections shared an item at a time, so that one added on each of two devices keeps both.
enum Kind<'a> {
    Link(&'a str),
    Hidden(&'a str),
    Alias(&'a str),
}

const LINKS: &str = "links/";
const HIDDEN: &str = "hidden/";
const ALIASES: &str = "aliases/";

impl Kind<'_> {
    fn of(path: &str) -> Option<Kind<'_>> {
        path.strip_prefix(LINKS)
            .map(Kind::Link)
            .or_else(|| path.strip_prefix(HIDDEN).map(Kind::Hidden))
            .or_else(|| path.strip_prefix(ALIASES).map(Kind::Alias))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Document {
    pub schema: u32,
    #[serde(default)]
    pub entries: Entries,
    /// Kept for an entry that's gone too, which is how another device learns it was taken away.
    #[serde(default)]
    pub changed: Stamps,
    /// Whatever a later version adds, carried along untouched.
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

impl Default for Document {
    fn default() -> Self {
        Document { schema: SCHEMA, entries: Entries::new(), changed: Stamps::new(), rest: Map::new() }
    }
}

#[derive(Debug, PartialEq)]
pub enum Unreadable {
    /// It isn't a document Orbit wrote.
    Damaged,
    /// A newer Orbit wrote it. Writing it back from here could lose something.
    Newer,
}

impl Document {
    pub fn parse(bytes: &[u8]) -> Result<Document, Unreadable> {
        // The version first: a newer document may not have today's shape.
        let value: Value = serde_json::from_slice(bytes).map_err(|_| Unreadable::Damaged)?;
        match value.get("schema").and_then(Value::as_u64) {
            Some(schema) if schema > SCHEMA as u64 => Err(Unreadable::Newer),
            Some(_) => serde_json::from_value(value).map_err(|_| Unreadable::Damaged),
            None => Err(Unreadable::Damaged),
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("a document always serialises")
    }

    /// This document with the device's own changes put in, each unless the document has a later
    /// one. `local` is the device's entries now and `dirty` the ones it changed since it last
    /// synced. Equal times keep the document's, so that every device settles on the same value.
    pub fn merged(&self, local: &Entries, dirty: &Stamps) -> Document {
        let mut out = self.clone();
        for (path, at) in dirty {
            if *at <= out.changed.get(path).copied().unwrap_or(0) {
                continue;
            }
            match local.get(path) {
                Some(value) => out.entries.insert(path.clone(), value.clone()),
                None => out.entries.remove(path),
            };
            out.changed.insert(path.clone(), *at);
        }
        out
    }
}

/// What one device remembers between syncs, so that a change made with no connection is still
/// known to be one after a restart.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Memory {
    /// The settings as they last were here.
    pub seen: Entries,
    /// Changed here and not yet on the server.
    pub dirty: Stamps,
    /// The times in the document as it last was on the server.
    pub changed: Stamps,
}

impl Memory {
    /// For a device that has just been connected. What it has already is offered as older than
    /// anything on the server: it fills gaps there and replaces nothing.
    pub fn on_connecting(settings: &Settings) -> Memory {
        let seen = entries(settings);
        let dirty = seen.keys().map(|path| (path.clone(), BEFORE_CONNECTING)).collect();
        Memory { seen, dirty, changed: Stamps::new() }
    }

    /// Marks what's different from last time as changed at `now`. Says whether anything was.
    pub fn note(&mut self, settings: &Settings, now: u64) -> bool {
        let entries = entries(settings);
        let paths: BTreeSet<&String> = self.seen.keys().chain(entries.keys()).collect();
        let changed: Vec<String> = paths.into_iter().filter(|path| self.seen.get(*path) != entries.get(*path)).cloned().collect();
        for path in &changed {
            // Later than any change this device knows of, even where its clock is behind the clock
            // of the device that made that one.
            let known = self.changed.get(path).max(self.dirty.get(path)).copied().unwrap_or(0);
            self.dirty.insert(path.clone(), now.max(known + 1));
        }
        self.seen = entries;
        !changed.is_empty()
    }

    /// `document` is on the server. Anything changed here after it was put together stays marked.
    pub fn settled(&mut self, document: &Document) {
        self.dirty.retain(|path, at| *at > document.changed.get(path).copied().unwrap_or(0));
        self.changed = document.changed.clone();
    }
}

fn to_value(settings: &Settings) -> Value {
    serde_json::to_value(settings).expect("settings always serialise")
}

fn pointer(path: &str) -> String {
    format!("/{}", path.replace('.', "/"))
}

fn link_value(link: &QuickLink) -> Value {
    serde_json::to_value(link).expect("a quicklink always serialises")
}

/// What of `settings` is shared and isn't at its default.
pub fn entries(settings: &Settings) -> Entries {
    let default = Settings::default();
    let (value, default_value) = (to_value(settings), to_value(&default));
    let mut out = Entries::new();
    for path in SCALARS {
        let pointer = pointer(path);
        if let Some(value) = value.pointer(&pointer) {
            if Some(value) != default_value.pointer(&pointer) {
                out.insert(path.to_string(), value.clone());
            }
        }
    }
    for link in &settings.links {
        if !default.links.contains(link) {
            out.insert(format!("{LINKS}{}", link.id), link_value(link));
        }
    }
    for link in &default.links {
        if !settings.links.iter().any(|other| other.id == link.id) {
            out.insert(format!("{LINKS}{}", link.id), Value::Null);
        }
    }
    for key in &settings.hidden {
        out.insert(format!("{HIDDEN}{key}"), Value::Bool(true));
    }
    for (key, alias) in &settings.aliases {
        out.insert(format!("{ALIASES}{key}"), Value::String(alias.clone()));
    }
    out
}

/// `settings` with every shared setting as `document` has it, and the rest as it was. A value this
/// version can't use leaves that one setting alone.
pub fn applied(settings: &Settings, document: &Document) -> Settings {
    let default = Settings::default();
    let default_value = to_value(&default);
    let mut out = settings.clone();
    for path in SCALARS {
        let pointer = pointer(path);
        let Some(want) = document.entries.get(*path).or_else(|| default_value.pointer(&pointer)) else { continue };
        let mut value = to_value(&out);
        let Some(place) = value.pointer_mut(&pointer).filter(|place| *place != want) else { continue };
        *place = want.clone();
        if let Ok(changed) = serde_json::from_value(value) {
            out = changed;
        }
    }

    let mut links = Vec::new();
    for link in &out.links {
        match document.entries.get(&format!("{LINKS}{}", link.id)) {
            Some(Value::Null) => {}
            Some(value) => links.push(read_link(&link.id, value).unwrap_or_else(|| link.clone())),
            None => links.extend(default.links.iter().find(|other| other.id == link.id).cloned()),
        }
    }
    for link in &default.links {
        let taken_away = document.entries.get(&format!("{LINKS}{}", link.id)).is_some();
        if !taken_away && !links.iter().any(|other| other.id == link.id) {
            links.push(link.clone());
        }
    }
    let mut hidden: Vec<String> = out.hidden.iter().filter(|key| document.entries.contains_key(&format!("{HIDDEN}{key}"))).cloned().collect();
    let mut aliases = BTreeMap::new();
    for (path, value) in &document.entries {
        match Kind::of(path) {
            Some(Kind::Link(id)) if !links.iter().any(|link| link.id == id) => links.extend(read_link(id, value)),
            Some(Kind::Hidden(key)) if *value == Value::Bool(true) && !hidden.iter().any(|other| other == key) => hidden.push(key.to_string()),
            Some(Kind::Alias(key)) => {
                if let Some(alias) = value.as_str() {
                    aliases.insert(key.to_string(), alias.to_string());
                }
            }
            _ => {}
        }
    }
    out.links = links;
    out.hidden = hidden;
    out.aliases = aliases;
    out
}

fn read_link(id: &str, value: &Value) -> Option<QuickLink> {
    serde_json::from_value::<QuickLink>(value.clone()).ok().filter(|link| link.id == id && !id.is_empty())
}

/// The address of a sync server as typed, without its last slash. It has to be https, so that the
/// token isn't sent in the clear, unless the server is on this device.
pub fn server_address(typed: &str) -> Result<String, &'static str> {
    let typed = typed.trim().trim_end_matches('/');
    if typed.is_empty() {
        return Err("Type your sync server's address first.");
    }
    let address = if typed.contains("://") { typed.to_string() } else { format!("https://{typed}") };
    let (secure, rest) = match address.split_once("://") {
        Some(("https", rest)) => (true, rest),
        Some(("http", rest)) => (false, rest),
        _ => return Err("That address isn't one Orbit can use. It should start with https://."),
    };
    if rest.is_empty() || rest.contains(|c: char| c.is_whitespace() || c.is_control() || "@?#\\\"".contains(c)) {
        return Err("That address isn't one Orbit can use. It should look like https://sync.example.com.");
    }
    let authority = rest.split('/').next().unwrap_or("");
    let (host, port) = authority.split_once(':').unwrap_or((authority, "443"));
    if host.is_empty() || port.parse::<u16>().is_err() {
        return Err("That address isn't one Orbit can use. It should look like https://sync.example.com.");
    }
    if !secure && !matches!(host, "127.0.0.1" | "localhost") {
        return Err("The address has to start with https://, so your token isn't sent in the clear.");
    }
    Ok(address)
}

/// A device's token as copied, if it can be one.
pub fn device_token(copied: &str) -> Option<&str> {
    let token = copied.trim();
    let fits = (16..=512).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~+/=".contains(&b));
    fits.then_some(token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{Appearance, IconStyle};
    use serde_json::json;

    /// A device and the server, as the platform drives them.
    struct Device {
        settings: Settings,
        memory: Memory,
    }

    #[derive(Default)]
    struct Server {
        document: Document,
        revision: u32,
    }

    impl Server {
        /// `false` is the server's 412.
        fn put(&mut self, revision: u32, document: &Document) -> bool {
            if revision != self.revision {
                return false;
            }
            // Through JSON, as it really travels.
            self.document = Document::parse(document.to_json().as_bytes()).unwrap();
            self.revision += 1;
            true
        }
    }

    impl Device {
        fn new(settings: Settings) -> Device {
            Device { memory: Memory::on_connecting(&settings), settings }
        }

        fn change(&mut self, now: u64, change: impl FnOnce(&mut Settings)) {
            change(&mut self.settings);
            self.memory.note(&self.settings, now);
        }

        /// Takes in what was fetched and gives what to send, if anything.
        fn take_in(&mut self, fetched: &Document) -> Option<Document> {
            let merged = fetched.merged(&self.memory.seen, &self.memory.dirty);
            self.settings = applied(&self.settings, &merged);
            self.memory.seen = entries(&self.settings);
            if merged == *fetched {
                self.memory.settled(fetched);
                return None;
            }
            Some(merged)
        }

        fn sync(&mut self, server: &mut Server) {
            if let Some(document) = self.take_in(&server.document.clone()) {
                assert!(server.put(server.revision, &document));
                self.memory.settled(&document);
            }
            assert!(self.memory.dirty.is_empty());
        }
    }

    fn link(id: &str, name: &str) -> QuickLink {
        QuickLink { id: id.into(), name: name.into(), url: format!("https://{id}.example"), alias: String::new(), open_with: String::new() }
    }

    fn two() -> (Device, Device, Server) {
        (Device::new(Settings::default()), Device::new(Settings::default()), Server::default())
    }

    #[test]
    fn defaults_share_nothing_and_an_empty_document_gives_them_back() {
        assert!(entries(&Settings::default()).is_empty());
        assert_eq!(applied(&Settings::default(), &Document::default()), Settings::default());
    }

    #[test]
    fn every_shared_path_is_a_real_setting() {
        let value = to_value(&Settings::default());
        for path in SCALARS {
            assert!(value.pointer(&pointer(path)).is_some(), "{path}");
        }
    }

    #[test]
    fn what_belongs_to_one_device_is_never_shared() {
        let mut s = Settings::default();
        s.launch_at_login = true;
        s.clipboard.enabled = true;
        s.clipboard.max_items = 5;
        s.hyper.enabled = true;
        s.snippets.expansion_enabled = true;
        s.integrations.one_password = true;
        s.extensions.enabled.push("something".into());
        s.onboarded = true;
        s.speedtest_accepted = true;
        s.launcher.hotkey = Some(orbit_hotkeys::Chord::parse("Ctrl+Alt+Space").unwrap());
        s.custom_commands.push(crate::settings::CustomCommand { id: "c".into(), name: "C".into(), program: "c.exe".into(), arguments: "--token secret".into(), working_dir: String::new(), alias: String::new() });
        s.emoji.recent.push("🙂".into());
        assert!(entries(&s).is_empty(), "{:?}", entries(&s));
        // And a document that names them anyway changes none of them.
        let mut document = Document::default();
        for path in ["launch_at_login", "clipboard.enabled", "hyper.enabled", "custom_commands", "extensions.enabled"] {
            document.entries.insert(path.into(), json!(true));
        }
        assert_eq!(applied(&s, &document), s);
    }

    #[test]
    fn a_change_reaches_the_other_device_and_so_does_taking_it_back() {
        let (mut a, mut b, mut server) = two();
        a.change(100, |s| {
            s.appearance = Appearance::Dark;
            s.links.push(link("news", "News"));
            s.hidden.push("app:notepad".into());
            s.aliases.insert("app:code".into(), "ed".into());
            s.launcher.widgets = vec![crate::widgets::WidgetSlot { kind: crate::widgets::WidgetKind::Weather, span: 12 }];
        });
        a.sync(&mut server);
        b.sync(&mut server);
        assert_eq!(b.settings, a.settings);

        b.change(200, |s| {
            s.appearance = Appearance::System;
            s.links.clear();
            s.hidden.clear();
            s.aliases.clear();
        });
        b.sync(&mut server);
        a.sync(&mut server);
        assert_eq!(a.settings, b.settings);
        assert!(a.settings.links.is_empty(), "the first quicklink stays gone too");
    }

    #[test]
    fn changes_to_different_settings_made_apart_are_both_kept() {
        let (mut a, mut b, mut server) = two();
        a.change(100, |s| s.links.push(link("a", "A")));
        b.change(110, |s| {
            s.links.push(link("b", "B"));
            s.launcher.glass = false;
        });
        a.sync(&mut server);
        b.sync(&mut server);
        a.sync(&mut server);
        for device in [&a, &b] {
            let ids: BTreeSet<&str> = device.settings.links.iter().map(|link| link.id.as_str()).collect();
            assert_eq!(ids, BTreeSet::from(["default-search", "a", "b"]));
            assert!(!device.settings.launcher.glass);
        }
    }

    #[test]
    fn a_refused_write_is_merged_with_what_got_there_first() {
        let (mut a, mut b, mut server) = two();
        a.change(100, |s| s.launcher.max_visible_rows = 7);
        b.change(200, |s| {
            s.launcher.max_visible_rows = 5;
            s.icon_style = IconStyle::Amber;
        });
        // Both fetch the same revision. A writes first, so B's write is refused.
        let (revision, fetched) = (server.revision, server.document.clone());
        let from_a = a.take_in(&fetched).unwrap();
        let from_b = b.take_in(&fetched).unwrap();
        assert!(server.put(revision, &from_a));
        a.memory.settled(&from_a);
        assert!(!server.put(revision, &from_b));
        assert!(!b.memory.dirty.is_empty(), "nothing is forgotten when a write is refused");
        b.sync(&mut server);
        a.sync(&mut server);
        assert_eq!(a.settings, b.settings);
        assert_eq!(a.settings.launcher.max_visible_rows, 5, "the later change");
        assert_eq!(a.settings.icon_style, IconStyle::Amber);
    }

    #[test]
    fn the_later_change_wins_whichever_device_syncs_first() {
        for early_first in [true, false] {
            let (mut early, mut late, mut server) = two();
            early.change(100, |s| s.appearance = Appearance::Light);
            late.change(200, |s| s.appearance = Appearance::Dark);
            if early_first {
                early.sync(&mut server);
                late.sync(&mut server);
            } else {
                late.sync(&mut server);
                early.sync(&mut server);
            }
            early.sync(&mut server);
            assert_eq!((early.settings.appearance, late.settings.appearance), (Appearance::Dark, Appearance::Dark));
        }
    }

    #[test]
    fn a_change_made_after_seeing_another_wins_even_from_a_slow_clock() {
        let (mut a, mut b, mut server) = two();
        a.change(1_000_000, |s| s.appearance = Appearance::Light);
        a.sync(&mut server);
        b.sync(&mut server);
        b.change(5, |s| s.appearance = Appearance::Dark);
        b.sync(&mut server);
        a.sync(&mut server);
        assert_eq!(a.settings.appearance, Appearance::Dark);
    }

    #[test]
    fn a_change_made_while_a_write_is_on_its_way_is_sent_next() {
        let (mut a, mut b, mut server) = two();
        a.change(100, |s| s.launcher.glass = false);
        let sent = a.take_in(&server.document.clone()).unwrap();
        a.change(150, |s| s.launcher.glass = true);
        assert!(server.put(0, &sent));
        a.memory.settled(&sent);
        assert_eq!(a.memory.dirty.len(), 1);
        a.sync(&mut server);
        b.sync(&mut server);
        assert!(b.settings.launcher.glass);
    }

    #[test]
    fn a_write_that_landed_without_an_answer_is_recognised() {
        let (mut a, _, mut server) = two();
        a.change(100, |s| s.launcher.glass = false);
        let sent = a.take_in(&server.document.clone()).unwrap();
        assert!(server.put(0, &sent));
        // No answer came, so nothing was settled. The next look finds it's already there.
        assert_eq!(a.take_in(&server.document.clone()), None);
        assert!(a.memory.dirty.is_empty());
    }

    #[test]
    fn a_device_connected_later_takes_what_is_there_and_adds_what_only_it_has() {
        let (mut a, _, mut server) = two();
        a.change(100, |s| {
            s.appearance = Appearance::Dark;
            s.links = vec![link("a", "A")];
        });
        a.sync(&mut server);
        let mut mine = Settings::default();
        mine.appearance = Appearance::Light;
        mine.launcher.glass = false;
        mine.links.push(link("mine", "Mine"));
        let mut late = Device::new(mine);
        late.sync(&mut server);
        a.sync(&mut server);
        for device in [&a, &late] {
            assert_eq!(device.settings.appearance, Appearance::Dark);
            assert!(!device.settings.launcher.glass);
            assert_eq!(device.settings.links.len(), 2, "the deleted first link isn't brought back");
        }
    }

    #[test]
    fn a_fresh_device_connected_first_costs_the_other_nothing() {
        let (mut fresh, _, mut server) = two();
        fresh.sync(&mut server);
        let mut mine = Settings::default();
        mine.launcher.max_visible_rows = 6;
        mine.links = vec![link("mine", "Mine")];
        let mut other = Device::new(mine.clone());
        other.sync(&mut server);
        assert_eq!(other.settings, mine);
        fresh.sync(&mut server);
        assert_eq!(fresh.settings, mine);
    }

    #[test]
    fn unsent_changes_survive_a_restart() {
        let (mut a, _, _) = two();
        a.change(100, |s| s.links.push(link("offline", "Offline")));
        let kept: Memory = serde_json::from_str(&serde_json::to_string(&a.memory).unwrap()).unwrap();
        assert_eq!(kept, a.memory);
        // Changed while Orbit wasn't running, or saved just before it stopped.
        let mut again = Device { settings: a.settings.clone(), memory: kept };
        again.settings.launcher.glass = false;
        assert!(again.memory.note(&again.settings, 200));
        assert_eq!(again.memory.dirty.len(), 2);
        assert!(!again.memory.note(&again.settings, 300), "and only once");
    }

    #[test]
    fn what_a_later_version_added_is_carried_along() {
        let text = r#"{"schema":1,"entries":{"icon_style":"neon","brand.new":{"a":1},"launcher.max_visible_rows":"lots","links/x":7},"changed":{"icon_style":50,"brand.new":50,"launcher.max_visible_rows":50,"links/x":50},"later":[1]}"#;
        let mut server = Server { document: Document::parse(text.as_bytes()).unwrap(), revision: 3 };
        let mut a = Device::new(Settings::default());
        assert_eq!(a.take_in(&server.document.clone()), None, "nothing to send back");
        assert_eq!(a.settings, Settings::default(), "and nothing it can't use is used");
        a.change(100, |s| s.launcher.glass = false);
        a.sync(&mut server);
        assert_eq!(server.document.entries["icon_style"], json!("neon"));
        assert_eq!(server.document.entries["brand.new"], json!({"a": 1}));
        assert_eq!(server.document.rest["later"], json!([1]));
    }

    #[test]
    fn a_newer_or_damaged_document_is_left_alone() {
        assert_eq!(Document::parse(br#"{"schema":2,"entries":[]}"#), Err(Unreadable::Newer));
        assert_eq!(Document::parse(br#"{"schema":1,"entries":[]}"#), Err(Unreadable::Damaged));
        assert_eq!(Document::parse(b"{}"), Err(Unreadable::Damaged));
        assert_eq!(Document::parse(b"<html>"), Err(Unreadable::Damaged));
    }

    #[test]
    fn addresses_have_to_be_safe_to_send_a_token_to() {
        assert_eq!(server_address(" sync.example.com/ ").as_deref(), Ok("https://sync.example.com"));
        assert_eq!(server_address("https://example.com/sync/").as_deref(), Ok("https://example.com/sync"));
        assert_eq!(server_address("http://127.0.0.1:8787").as_deref(), Ok("http://127.0.0.1:8787"));
        for wrong in ["", "http://sync.example.com", "http://127.0.0.1.example.com", "ftp://example.com", "https://", "https://example.com:port", "https://me@example.com", "https://a b", "https://example.com?x"] {
            assert!(server_address(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn tokens_are_one_plain_word() {
        let token = "aB3_-".repeat(9);
        assert_eq!(device_token(&format!(" {token}\r\n")), Some(token.as_str()));
        for wrong in ["", "short", "two words that are long enough", "a-token-with\r\nInjected: header", "https://example.com/?a=b&c=d"] {
            assert_eq!(device_token(wrong), None, "{wrong}");
        }
    }
}
