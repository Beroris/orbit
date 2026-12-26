//! Settings shared between devices through one small JSON document on a server of the user's own.
//!
//! The document holds one entry for each setting that isn't at its default, and when each was last
//! changed. Two devices that changed different settings both keep their change. When both changed
//! the same one, the later change wins, on every device. Talking to the server is the platform's
//! part: this module decides what the document says.
//!
//! Only what's named here is shared. Everything else belongs to one device: its shortcuts and
//! keyboard hooks, its screen, clipboard history (where a shorter limit deletes things), custom
//! commands and extensions (which run programs), and what was agreed to there.
//!
//! Some of what's shared only means something on one system: an app's id, a file's path. Those
//! entries are under `on/windows/`, `on/macos/` or `on/linux/`, so they go between two Windows PCs
//! but never to a Mac. A Mac keeps them in the document as it does anything else it doesn't know.

use crate::settings::{QuickLink, Settings};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

/// 1 was in test builds only. It gave a Mac the paths and app ids of a PC, and favourites were one
/// value. An Orbit that knows only 1 takes 2 for a newer one's and never writes over it.
pub const SCHEMA: u32 = 2;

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
    "launcher.preserve_query",
    "launcher.max_visible_rows",
    "launcher.focus_running_app",
    "launcher.hotkey_toggles_app",
    "launcher.keyboard",
    "launcher.favorites_only",
    "launcher.glass",
    "launcher.fit_results",
    "launcher.animate",
    "launcher.pass_through_in_games",
    "launcher.copy_formatted",
    "launcher.scope_tabs",
    "launcher.click",
    "launcher.widgets",
    "launcher.show_widgets",
];

/// The same, but only between devices with the same system: these are names of programs.
const OWN_SCALARS: &[&str] = &["launcher.excluded_apps"];

// What's shared an item at a time, so that one added on each of two devices keeps both.
const LINKS: &str = "links/";
/// The app a quicklink opens with, by the link's id. Always under a system.
const OPEN_WITH: &str = "open_with/";
const HIDDEN: &str = "hidden/";
const ALIASES: &str = "aliases/";
const PINNED: &str = "pinned/";
const EMOJI: &str = "emoji.pinned/";
/// The order favourites are in. Always under a system, since its own apps are among them.
const PINNED_ORDER: &str = "pinned.order";
const EMOJI_ORDER: &str = "emoji.order";

/// `path` as it is for one system only.
fn own(system: &str, path: &str) -> String {
    format!("on/{system}/{path}")
}

/// Whether a quicklink opens something on the computer it was made on. Asked the same way on every
/// system, unlike `links::is_path`: a Mac has to know a Windows path when it sees one.
fn is_local(url: &str) -> bool {
    let url = url.trim().trim_matches('"');
    let bytes = url.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes.get(2), None | Some(b'\\' | b'/'));
    let rooted = url.starts_with('/') && !url.starts_with("//");
    drive || rooted || url.starts_with("\\\\") || url.starts_with('~') || url.starts_with('%') || url.get(..5).is_some_and(|scheme| scheme.eq_ignore_ascii_case("file:"))
}

/// Whether what a key names is only on this system, or only on this device: its apps, its custom
/// commands, and quicklinks to its files.
fn is_own(key: &str, links: &[QuickLink]) -> bool {
    key.starts_with("app:")
        || key.starts_with("custom:")
        || key.strip_prefix("link:").is_some_and(|id| links.iter().any(|link| link.id == id && is_local(&link.url)))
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
            // From a test build, which has everything in it in its own settings too: started afresh.
            Some(schema) if schema < SCHEMA as u64 => Ok(Document::default()),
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
    /// The document's version these paths are from. 0 in what a test build wrote.
    schema: u32,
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
        Memory { schema: SCHEMA, seen, dirty, changed: Stamps::new() }
    }

    /// What was kept from the last time Orbit ran. The device starts over as one that has just been
    /// connected when that can't be compared with `settings`:
    /// - An earlier version kept it, about paths that aren't there any more.
    /// - `were_read` is false: the file of settings was missing or damaged, so these are the
    ///   defaults. They'd pass for changes made here, and every other device would be reset too.
    pub fn brought_up_to_date(self, settings: &Settings, were_read: bool) -> Memory {
        if were_read && self.schema == SCHEMA { self } else { Memory::on_connecting(settings) }
    }

    /// Marks what's different from last time as changed at `now`. Says whether anything was.
    pub fn note(&mut self, settings: &Settings, now: u64) -> bool {
        self.note_entries(entries(settings), now)
    }

    fn note_entries(&mut self, entries: Entries, now: u64) -> bool {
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
    entries_on(std::env::consts::OS, settings)
}

/// `settings` with every shared setting as `document` has it, and the rest as it was. A value this
/// version can't use leaves that one setting alone.
pub fn applied(settings: &Settings, document: &Document) -> Settings {
    applied_on(std::env::consts::OS, settings, document)
}

/// Every setting shared as one value: its path in the document, and its place in settings.json.
fn scalars(system: &str) -> impl Iterator<Item = (String, String)> {
    let own = OWN_SCALARS.iter().map(move |path| (own(system, path), pointer(path)));
    SCALARS.iter().map(|path| (path.to_string(), pointer(path))).chain(own)
}

fn entries_on(system: &str, settings: &Settings) -> Entries {
    let default = Settings::default();
    let (value, default_value) = (to_value(settings), to_value(&default));
    let mut out = Entries::new();
    for (path, pointer) in scalars(system) {
        if let Some(value) = value.pointer(&pointer) {
            if Some(value) != default_value.pointer(&pointer) {
                out.insert(path, value.clone());
            }
        }
    }
    for link in &settings.links {
        if is_local(&link.url) {
            out.insert(own(system, &format!("{LINKS}{}", link.id)), link_value(link));
            continue;
        }
        let mut shared = link.clone();
        let app = std::mem::take(&mut shared.open_with);
        if !default.links.contains(&shared) {
            out.insert(format!("{LINKS}{}", link.id), link_value(&shared));
        }
        if !app.is_empty() {
            out.insert(own(system, &format!("{OPEN_WITH}{}", link.id)), Value::String(app));
        }
    }
    for link in &default.links {
        if !settings.links.iter().any(|other| other.id == link.id && !is_local(&other.url)) {
            out.insert(format!("{LINKS}{}", link.id), Value::Null);
        }
    }
    let place = |kind: &str, key: &str| {
        let path = format!("{kind}{key}");
        if is_own(key, &settings.links) { own(system, &path) } else { path }
    };
    out.extend(settings.hidden.iter().map(|key| (place(HIDDEN, key), Value::Bool(true))));
    out.extend(settings.aliases.iter().map(|(key, alias)| (place(ALIASES, key), Value::String(alias.clone()))));
    out.extend(settings.pinned.iter().map(|key| (place(PINNED, key), Value::Bool(true))));
    out.extend(settings.emoji.pinned.iter().map(|glyph| (format!("{EMOJI}{glyph}"), Value::Bool(true))));
    for (path, list) in [(own(system, PINNED_ORDER), &settings.pinned), (EMOJI_ORDER.to_string(), &settings.emoji.pinned)] {
        if !list.is_empty() {
            out.insert(path, Value::from(list.clone()));
        }
    }
    out
}

/// The entries of one kind for this system, shared and its own, without what comes before the key.
fn of_kind<'a>(document: &'a Document, system: &str, kind: &str) -> Vec<(&'a str, &'a str, &'a Value)> {
    let own = own(system, kind);
    let find = |path: &'a String| path.strip_prefix(kind).or_else(|| path.strip_prefix(own.as_str()));
    document.entries.iter().filter_map(|(path, value)| Some((find(path)?, path.as_str(), value))).collect()
}

/// A list whose items are shared one by one, in the order it was last put in. What has been added
/// elsewhere since comes after, the newest last, so every device has the same list.
fn in_order(document: &Document, system: &str, kind: &str, order: &str) -> Vec<String> {
    let mut items: Vec<(u64, &str)> = of_kind(document, system, kind)
        .into_iter()
        .filter(|(_, _, value)| **value == Value::Bool(true))
        .map(|(key, path, _)| (document.changed.get(path).copied().unwrap_or(0), key))
        .collect();
    items.sort();
    let mut out: Vec<String> = Vec::with_capacity(items.len());
    let order = document.entries.get(order).and_then(Value::as_array);
    let ordered = order.into_iter().flatten().filter_map(Value::as_str).filter(|key| items.iter().any(|(_, item)| item == key));
    for key in ordered.chain(items.iter().map(|(_, key)| *key)) {
        if !out.iter().any(|other| other == key) {
            out.push(key.to_string());
        }
    }
    out
}

fn applied_on(system: &str, settings: &Settings, document: &Document) -> Settings {
    let default = Settings::default();
    let default_value = to_value(&default);
    let mut out = settings.clone();
    for (path, pointer) in scalars(system) {
        let Some(want) = document.entries.get(&path).or_else(|| default_value.pointer(&pointer)) else { continue };
        let mut value = to_value(&out);
        let Some(place) = value.pointer_mut(&pointer).filter(|place| *place != want) else { continue };
        *place = want.clone();
        if let Ok(changed) = serde_json::from_value(value) {
            out = changed;
        }
    }
    out.links = links(system, &out.links, &default.links, document);

    // What's hidden stays in the order it's in here, which nothing depends on.
    let hidden: Vec<&str> = of_kind(document, system, HIDDEN).into_iter().filter(|(_, _, value)| **value == Value::Bool(true)).map(|(key, ..)| key).collect();
    out.hidden.retain(|key| hidden.contains(&key.as_str()));
    for key in hidden {
        if !out.hidden.iter().any(|other| other == key) {
            out.hidden.push(key.to_string());
        }
    }
    out.aliases = of_kind(document, system, ALIASES).into_iter().filter_map(|(key, _, value)| Some((key.to_string(), value.as_str()?.to_string()))).collect();
    out.pinned = in_order(document, system, PINNED, &own(system, PINNED_ORDER));
    out.emoji.pinned = in_order(document, system, EMOJI, EMOJI_ORDER);
    out
}

/// The quicklinks `document` has for this system, those that are here already in the order they're in.
fn links(system: &str, here: &[QuickLink], default: &[QuickLink], document: &Document) -> Vec<QuickLink> {
    let mut ids: Vec<&str> = here.iter().chain(default).map(|link| link.id.as_str()).collect();
    ids.extend(of_kind(document, system, LINKS).into_iter().map(|(id, ..)| id));
    let mut out: Vec<QuickLink> = Vec::new();
    for id in ids {
        if out.iter().any(|link| link.id == id) {
            continue;
        }
        let as_here = || here.iter().find(|link| link.id == id).cloned();
        let path = format!("{LINKS}{id}");
        // One to a file here goes before a web link of the same id from another system.
        if let Some(value) = document.entries.get(&own(system, &path)) {
            out.extend(read_link(id, value).or_else(as_here));
            continue;
        }
        let link = match document.entries.get(&path) {
            Some(Value::Null) => None,
            Some(value) => match read_link(id, value) {
                // Only a test build or a mistake would share a path. It isn't one from here.
                Some(link) if is_local(&link.url) => None,
                Some(link) => Some(link),
                None => as_here(),
            },
            None => default.iter().find(|link| link.id == id).cloned(),
        };
        out.extend(link.map(|link| {
            let app = document.entries.get(&own(system, &format!("{OPEN_WITH}{id}"))).and_then(Value::as_str);
            QuickLink { open_with: app.unwrap_or_default().to_string(), ..link }
        }));
    }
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
        system: &'static str,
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
            Device::on("windows", settings)
        }

        fn on(system: &'static str, settings: Settings) -> Device {
            let seen = entries_on(system, &settings);
            let dirty = seen.keys().map(|path| (path.clone(), BEFORE_CONNECTING)).collect();
            Device { system, memory: Memory { schema: SCHEMA, seen, dirty, changed: Stamps::new() }, settings }
        }

        fn change(&mut self, now: u64, change: impl FnOnce(&mut Settings)) {
            change(&mut self.settings);
            self.memory.note_entries(entries_on(self.system, &self.settings), now);
        }

        /// Takes in what was fetched and gives what to send, if anything.
        fn take_in(&mut self, fetched: &Document) -> Option<Document> {
            let merged = fetched.merged(&self.memory.seen, &self.memory.dirty);
            self.settings = applied_on(self.system, &self.settings, &merged);
            self.memory.seen = entries_on(self.system, &self.settings);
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
        for (path, pointer) in scalars("windows") {
            assert!(value.pointer(&pointer).is_some(), "{path}");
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
        let mut again = Device { system: a.system, settings: a.settings.clone(), memory: kept.brought_up_to_date(&a.settings, true) };
        assert_eq!(again.memory, a.memory);
        again.settings.launcher.glass = false;
        let now = entries_on(again.system, &again.settings);
        assert!(again.memory.note_entries(now.clone(), 200));
        assert_eq!(again.memory.dirty.len(), 2);
        assert!(!again.memory.note_entries(now, 300), "and only once");
    }

    #[test]
    fn a_lost_settings_file_resets_no_other_device() {
        let (mut a, mut b, mut server) = two();
        a.change(100, |s| {
            s.appearance = Appearance::Dark;
            s.links = vec![link("wiki", "Wiki")];
            s.pinned = vec!["link:wiki".into()];
        });
        a.sync(&mut server);
        b.sync(&mut server);
        let shared = b.settings.clone();
        // Damaged, so Orbit starts with the defaults, and only what sync remembers is left.
        a.settings = Settings::default();
        a.memory = a.memory.brought_up_to_date(&a.settings, false);
        a.memory.note_entries(entries_on(a.system, &a.settings), 200);
        a.sync(&mut server);
        b.sync(&mut server);
        assert_eq!(b.settings, shared);
        assert_eq!(a.settings, shared, "and it has its own back");
    }

    #[test]
    fn what_a_later_version_added_is_carried_along() {
        let text = r#"{"schema":2,"entries":{"icon_style":"neon","brand.new":{"a":1},"launcher.max_visible_rows":"lots","links/x":7},"changed":{"icon_style":50,"brand.new":50,"launcher.max_visible_rows":50,"links/x":50},"later":[1]}"#;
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
        assert_eq!(Document::parse(br#"{"schema":3,"entries":[]}"#), Err(Unreadable::Newer));
        assert_eq!(Document::parse(br#"{"schema":2,"entries":[]}"#), Err(Unreadable::Damaged));
        assert_eq!(Document::parse(b"{}"), Err(Unreadable::Damaged));
        assert_eq!(Document::parse(b"<html>"), Err(Unreadable::Damaged));
    }

    fn pc_and_mac() -> (Device, Device, Server) {
        (Device::on("windows", Settings::default()), Device::on("macos", Settings::default()), Server::default())
    }

    fn ids(device: &Device) -> Vec<&str> {
        device.settings.links.iter().map(|link| link.id.as_str()).collect()
    }

    #[test]
    fn what_only_one_system_has_stays_there_and_reaches_another_device_like_it() {
        let (mut pc, mut mac, mut server) = pc_and_mac();
        pc.change(100, |s| {
            s.links.push(QuickLink { url: r"C:\Users\me\Work".into(), ..link("work", "Work") });
            s.links.push(QuickLink { open_with: "firefox.exe".into(), ..link("news", "News") });
            s.launcher.excluded_apps = vec!["game.exe".into()];
            s.hidden = vec!["app:notepad".into(), "cmd:help".into(), "link:work".into()];
            s.aliases = BTreeMap::from([("app:code".into(), "ed".into()), ("cmd:notes".into(), "n".into())]);
            s.pinned = vec!["app:code".into(), "link:news".into(), "link:work".into(), "custom:build".into()];
        });
        mac.change(110, |s| {
            s.links.push(QuickLink { url: "~/Downloads".into(), ..link("downloads", "Downloads") });
            s.pinned = vec!["app:com.apple.Safari".into()];
        });
        pc.sync(&mut server);
        mac.sync(&mut server);
        pc.sync(&mut server);
        assert_eq!(ids(&mac), ["default-search", "downloads", "news"]);
        assert_eq!(mac.settings.links[2].open_with, "", "a Mac has no firefox.exe");
        assert!(mac.settings.launcher.excluded_apps.is_empty());
        assert_eq!(mac.settings.hidden, ["cmd:help"]);
        assert_eq!(mac.settings.aliases, BTreeMap::from([("cmd:notes".into(), "n".into())]));
        assert_eq!(mac.settings.pinned, ["app:com.apple.Safari", "link:news"]);
        assert_eq!(ids(&pc), ["default-search", "work", "news"], "and the PC doesn't get the Mac's folder");
        assert_eq!(pc.settings.links[2].open_with, "firefox.exe");

        // The Mac picks an app of its own for the same link, and renames it.
        mac.change(200, |s| {
            s.links[2].open_with = "org.mozilla.firefox".into();
            s.links[2].name = "The News".into();
        });
        mac.sync(&mut server);
        pc.sync(&mut server);
        assert_eq!((pc.settings.links[2].name.as_str(), pc.settings.links[2].open_with.as_str()), ("The News", "firefox.exe"));

        let mut laptop = Device::on("windows", Settings::default());
        laptop.sync(&mut server);
        assert_eq!(entries_on("windows", &laptop.settings), entries_on("windows", &pc.settings), "another PC gets all of the PC's");
        assert_eq!(laptop.settings.pinned, pc.settings.pinned, "in its order");
    }

    #[test]
    fn a_link_that_becomes_a_path_leaves_the_other_system_and_comes_back_with_its_address() {
        let (mut pc, mut mac, mut server) = pc_and_mac();
        pc.change(100, |s| s.links[0].url = r"D:\Search".into());
        pc.sync(&mut server);
        mac.sync(&mut server);
        pc.sync(&mut server);
        assert!(mac.settings.links.is_empty(), "it isn't the web search it was");
        assert_eq!(pc.settings.links[0].url, r"D:\Search");
        pc.change(200, |s| s.links = Settings::default().links);
        pc.sync(&mut server);
        mac.sync(&mut server);
        assert_eq!(mac.settings.links, Settings::default().links);
    }

    #[test]
    fn two_links_that_share_an_id_never_become_one_or_two_of_the_same() {
        let (mut pc, mut mac, mut server) = pc_and_mac();
        pc.change(100, |s| s.links.push(QuickLink { url: r"C:\Docs".into(), ..link("docs", "Docs") }));
        mac.change(110, |s| s.links.push(link("docs", "Docs")));
        for _ in 0..2 {
            pc.sync(&mut server);
            mac.sync(&mut server);
        }
        assert_eq!((ids(&pc), ids(&mac)), (vec!["default-search", "docs"], vec!["default-search", "docs"]));
        assert_eq!((pc.settings.links[1].url.as_str(), mac.settings.links[1].url.as_str()), (r"C:\Docs", "https://docs.example"));
    }

    #[test]
    fn favourites_changed_apart_are_all_kept() {
        let (mut pc, mut mac, mut server) = pc_and_mac();
        pc.change(50, |s| {
            s.pinned = vec!["app:code".into(), "cmd:notes".into()];
            s.emoji.pinned = vec!["🙂".into(), "🎉".into()];
        });
        pc.sync(&mut server);
        mac.sync(&mut server);
        pc.change(100, |s| {
            s.pinned.insert(0, "cmd:emoji".into());
            s.emoji.pinned.insert(0, "👍".into());
        });
        mac.change(110, |s| {
            s.pinned = vec!["cmd:timer".into(), "cmd:notes".into()];
            s.emoji.pinned = vec!["🎉".into(), "🔥".into()];
        });
        for _ in 0..2 {
            pc.sync(&mut server);
            mac.sync(&mut server);
        }
        assert_eq!(pc.settings.pinned, ["cmd:emoji", "app:code", "cmd:notes", "cmd:timer"], "each system keeps its own order");
        assert_eq!(mac.settings.pinned, ["cmd:timer", "cmd:notes", "cmd:emoji"]);
        assert_eq!(mac.settings.emoji.pinned, ["🎉", "🔥", "👍"], "one taken off is gone, and two added are both there");
        assert_eq!(pc.settings.emoji.pinned, mac.settings.emoji.pinned);
        pc.change(200, |s| s.pinned.retain(|key| key != "cmd:notes"));
        pc.sync(&mut server);
        mac.sync(&mut server);
        assert_eq!(mac.settings.pinned, ["cmd:timer", "cmd:emoji"]);
    }

    /// Whatever a document holds, taking it in must not look like a change made here: that would be
    /// sent, taken in elsewhere, and so on for ever.
    #[test]
    fn taking_in_a_document_is_never_a_change_of_its_own() {
        let (mut pc, mut mac, mut server) = pc_and_mac();
        pc.change(100, |s| {
            s.links = vec![link("a", "A"), QuickLink { url: "file:///c:/x".into(), ..link("b", "B") }];
            s.pinned = vec!["link:b".into(), "app:x".into(), "link:a".into(), "link:gone".into()];
            s.hidden = vec!["link:a".into(), "app:y".into()];
        });
        mac.change(100, |s| s.pinned = vec!["link:b".into(), "cmd:help".into()]);
        for _ in 0..3 {
            pc.sync(&mut server);
            mac.sync(&mut server);
        }
        let revision = server.revision;
        for device in [&mut pc, &mut mac] {
            device.sync(&mut server);
            device.change(900, |_| {});
            assert!(device.memory.dirty.is_empty(), "{:?}", device.memory.dirty);
        }
        assert_eq!(server.revision, revision);
    }

    /// The build before this one (`SCHEMA` 1) against a document from this one, and the other way.
    #[test]
    fn an_orbit_that_knows_only_the_first_format_can_undo_nothing() {
        let (mut pc, _, mut server) = pc_and_mac();
        pc.change(100, |s| s.pinned = vec!["cmd:notes".into()]);
        pc.sync(&mut server);
        let text: Value = serde_json::from_str(&server.document.to_json()).unwrap();
        assert!(text["schema"].as_u64() > Some(1), "its test for a newer document, which it then leaves alone");

        let old = br#"{"schema":1,"entries":{"pinned":["app:notepad"],"links/x":{"id":"x","name":"X","url":"C:\\x","alias":""}},"changed":{"pinned":9999999999999,"links/x":9999999999999}}"#;
        let mut server = Server { document: Document::parse(old).unwrap(), revision: 7 };
        pc.memory = serde_json::from_value::<Memory>(json!({"seen": {"pinned": ["cmd:notes"]}, "dirty": {"pinned": 5}})).unwrap().brought_up_to_date(&pc.settings, true);
        let before = pc.settings.clone();
        assert!(pc.take_in(&server.document.clone()).is_some(), "it starts the document afresh");
        assert_eq!(pc.settings, before, "from its own settings, and loses none");
        pc.sync(&mut server);
        assert_eq!(server.document.schema, SCHEMA);
        assert!(server.document.entries.contains_key("pinned/cmd:notes") && !server.document.entries.contains_key("pinned"));
    }

    #[test]
    fn paths_are_known_on_every_system() {
        for local in [r"C:\", "c:/x", "D:", r"\\nas\films", "~/Downloads", "~", "/Applications", r"%APPDATA%\x", "file:///x", "FILE:x", r#" "C:\Program Files\x" "#] {
            assert!(is_local(local), "{local}");
        }
        for web in ["https://a.example/~me", "a.example", "//a.example/x", "mailto:a@b.example", "ms-settings:display", "{url}", "", "c", "é:x"] {
            assert!(!is_local(web), "{web}");
        }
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
