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

/// Whether `path` is where a quicklink is, shared or some system's own.
fn is_link_path(path: &str) -> bool {
    path.strip_prefix("on/").and_then(|rest| rest.split_once('/')).map_or(path, |(_, rest)| rest).starts_with(LINKS)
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
    pub entries: Entries,
    /// Kept for an entry that's gone too, which is how another device learns it was taken away.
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
    fn merged(&self, local: &Entries, dirty: &Stamps) -> Document {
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
    seen: Entries,
    /// Changed here and not yet on the server.
    dirty: Stamps,
    /// The times in the document as this device last took it in.
    changed: Stamps,
    /// Entries of that document this device has otherwise or not at all: another system's, and what
    /// a later version added. They're never this device's to put back.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    others: BTreeSet<String>,
    /// Where that document had quicklinks. A time isn't enough to tell: a deleted one has that too.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    links: BTreeSet<String>,
    /// What this will be once settings that came in are in their file. Written down first, so that a
    /// crash in between doesn't leave them looking like changes made here.
    #[serde(skip_serializing_if = "Option::is_none")]
    arriving: Option<Box<Memory>>,
}

/// What comes of a document from the server. Nothing has changed yet: see [`Memory::take_in`].
pub struct Taken {
    /// The settings as every device will have them.
    pub settings: Settings,
    /// The document as the server should have it.
    pub document: Document,
    /// Whether that isn't what it has now.
    pub is_news: bool,
    /// What to remember once `settings` are in their file.
    pub memory: Memory,
}

impl Memory {
    /// For a device that has just been connected. What it has already is offered as older than
    /// anything on the server: it fills gaps there and replaces nothing.
    pub fn on_connecting(settings: &Settings) -> Memory {
        Memory::new(entries(settings))
    }

    fn new(seen: Entries) -> Memory {
        let dirty = seen.keys().map(|path| (path.clone(), BEFORE_CONNECTING)).collect();
        Memory { schema: SCHEMA, seen, dirty, ..Default::default() }
    }

    /// `settings` with what's shared as it last was here. For when their file was missing or damaged
    /// and they're the defaults, which would pass for changes and reset every other device.
    pub fn restored(&self, settings: &Settings) -> Settings {
        self.restored_on(std::env::consts::OS, settings)
    }

    fn restored_on(&self, system: &str, settings: &Settings) -> Settings {
        if self.schema != SCHEMA {
            return settings.clone();
        }
        applied_on(system, settings, &Document { entries: self.seen.clone(), changed: self.changed.clone(), ..Default::default() })
    }

    /// What was kept from the last time Orbit ran, for the settings it starts with. What an earlier
    /// version kept is about paths that aren't there any more, so the device starts over as one that
    /// has just been connected.
    pub fn resumed(self, settings: &Settings) -> Memory {
        self.resumed_with(entries(settings))
    }

    fn resumed_with(mut self, now: Entries) -> Memory {
        if self.schema != SCHEMA {
            return Memory::new(now);
        }
        // Orbit stopped while settings were coming in. Those that are in the file did come in.
        if let Some(new) = self.arriving.take() {
            let paths: BTreeSet<&String> = self.seen.keys().chain(new.seen.keys()).chain(new.changed.keys()).chain(new.dirty.keys()).collect();
            let arrived: Vec<String> = paths.into_iter().filter(|path| now.get(*path) == new.seen.get(*path)).cloned().collect();
            for path in arrived {
                put(&mut self.seen, &path, new.seen.get(&path).cloned());
                put(&mut self.dirty, &path, new.dirty.get(&path).copied());
                put(&mut self.changed, &path, new.changed.get(&path).copied());
                if new.links.contains(&path) { self.links.insert(path) } else { self.links.remove(&path) };
            }
            self.others = new.others;
        }
        self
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
            self.dirty.insert(path.clone(), now.max(known.saturating_add(1)));
        }
        self.seen = entries;
        !changed.is_empty()
    }

    /// How many changes the server doesn't have yet.
    pub fn waiting(&self) -> usize {
        self.dirty.len()
    }

    /// Puts what `fetched` says together with what's here. `settings` have been through
    /// [`Memory::note`]. Nothing here changes: when the settings that come of it are different, the
    /// host says so with [`Memory::expect`], writes the settings to their file, and only then
    /// remembers what [`Taken::memory`] has. When it can't, all is as it was.
    pub fn take_in(&self, settings: &Settings, fetched: &Document) -> Taken {
        self.take_in_on(std::env::consts::OS, settings, fetched)
    }

    fn take_in_on(&self, system: &str, settings: &Settings, fetched: &Document) -> Taken {
        let mut memory = self.clone();
        memory.arriving = None;
        let mut settings = settings.clone();
        memory.keep_both(system, &mut settings, fetched);
        let missing = memory.offer_again(fetched);
        let document = fetched.merged(&memory.seen, &memory.dirty);
        let settings = applied_on(system, &settings, &document);
        memory.seen = entries_on(system, &settings);
        memory.changed = fetched.changed.clone();
        memory.links.retain(|path| missing.contains_key(path));
        memory.links.extend(fetched.entries.keys().filter(|path| is_link_path(path)).cloned());
        memory.changed.extend(missing);
        // The order of a list is as it's drawn here, with what was added since, and still ours.
        let is_order = |path: &str| path.ends_with(PINNED_ORDER) || path == EMOJI_ORDER;
        let ours = |path: &str, value: &Value| memory.seen.get(path).is_some_and(|seen| seen == value || is_order(path));
        memory.others = document.entries.iter().filter(|(path, value)| !ours(path, value)).map(|(path, _)| path.clone()).collect();
        let is_news = document != *fetched;
        if !is_news {
            memory.settled(fetched);
        }
        Taken { settings, document, is_news, memory }
    }

    /// A server can lose its document, or go back to an older copy of it. What this device has seen
    /// there and isn't there now wasn't taken away by anyone, as that would have a later time. So
    /// it's offered again, rather than taken for the defaults. Gives what that was.
    fn offer_again(&mut self, fetched: &Document) -> Stamps {
        let is_missing = |path: &str, at: u64| at > fetched.changed.get(path).copied().unwrap_or(0) && !self.others.contains(path);
        let missing: Stamps = self.changed.iter().filter(|(path, at)| is_missing(path, **at)).map(|(path, at)| (path.clone(), *at)).collect();
        for (path, at) in &missing {
            self.dirty.entry(path.clone()).or_insert(*at);
        }
        missing
    }

    /// Ids of quicklinks come from their names, so two devices can each have made a "Docs" for a
    /// different address without knowing of the other's. The one here gets an id of its own then.
    fn keep_both(&mut self, system: &str, settings: &mut Settings, fetched: &Document) {
        let default = Settings::default();
        for at in 0..settings.links.len() {
            let link = &settings.links[at];
            let path = link_path(system, link);
            let Some(when) = self.dirty.get(&path).copied() else { continue };
            let shared = format!("{LINKS}{}", link.id);
            let owned = own(system, &shared);
            let changed = |path: &str| fetched.changed.get(path).copied().unwrap_or(0);
            // Another device made it a link of this system's own, before it was changed here.
            let has_moved = path == shared && !fetched.entries.contains_key(&path) && fetched.entries.contains_key(&owned) && when > changed(&path);
            if (self.links.contains(&path) && !self.others.contains(&path) && !has_moved) || default.links.iter().any(|first| first.id == link.id) {
                continue;
            }
            // The one this system would show by that id, unless it's this very link, whose address
            // has changed between one that's shared and one that's this system's own.
            let was_this = |path: &str| self.dirty.get(path).is_some_and(|at| *at > changed(path)) && !self.seen.contains_key(path);
            let theirs = [&owned, &shared].into_iter().filter(|path| !was_this(path)).find_map(|path| read_link(&link.id, fetched.entries.get(path)?));
            let clashes = match theirs {
                Some(theirs) => theirs.url != link.url,
                // There was another by that name. It being deleted later says nothing of this one.
                None => when <= changed(&path),
            };
            if !clashes {
                continue;
            }
            let ending = |id: &str| format!("{LINKS}{id}");
            let taken = |id: &str| settings.links.iter().any(|link| link.id == id) || fetched.changed.keys().chain(fetched.entries.keys()).any(|path| path.ends_with(&ending(id)));
            let Some(id) = (2..).map(|n| format!("{}-{n}", link.id)).find(|id| !taken(id)) else { continue };
            let (old_key, new_key) = (format!("link:{}", link.id), format!("link:{id}"));
            settings.links[at].id = id;
            for key in settings.pinned.iter_mut().chain(&mut settings.hidden).filter(|key| **key == old_key) {
                key.clone_from(&new_key);
            }
            if let Some(alias) = settings.aliases.remove(&old_key) {
                settings.aliases.insert(new_key, alias);
            }
            // It was never on the server by its old id, so there's nothing to take away there.
            let now = entries_on(system, settings);
            self.dirty.retain(|path, _| now.contains_key(path) || !self.seen.contains_key(path));
            for path in now.keys().filter(|path| self.seen.get(*path) != now.get(*path)) {
                self.dirty.entry(path.clone()).or_insert(when);
            }
            self.seen = now;
        }
    }

    /// The settings of `taken` are about to be written to their file.
    pub fn expect(&mut self, taken: &Taken) {
        self.arriving = Some(Box::new(taken.memory.clone()));
    }

    /// They couldn't be.
    pub fn expect_nothing(&mut self) {
        self.arriving = None;
    }

    /// `document` is on the server. Anything changed here after it was put together stays marked.
    pub fn settled(&mut self, document: &Document) {
        self.dirty.retain(|path, at| *at > document.changed.get(path).copied().unwrap_or(0));
        self.changed = document.changed.clone();
        self.links = document.entries.keys().filter(|path| is_link_path(path)).cloned().collect();
    }
}

fn put<T>(map: &mut BTreeMap<String, T>, path: &str, value: Option<T>) {
    match value {
        Some(value) => map.insert(path.to_string(), value),
        None => map.remove(path),
    };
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

/// Where a quicklink is in the document.
fn link_path(system: &str, link: &QuickLink) -> String {
    let path = format!("{LINKS}{}", link.id);
    if is_local(&link.url) { own(system, &path) } else { path }
}

/// What of `settings` is shared and isn't at its default.
fn entries(settings: &Settings) -> Entries {
    entries_on(std::env::consts::OS, settings)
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
            out.insert(link_path(system, link), link_value(link));
            continue;
        }
        let mut shared = link.clone();
        let app = std::mem::take(&mut shared.open_with);
        if !default.links.contains(&shared) {
            out.insert(link_path(system, link), link_value(&shared));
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

/// The same, for a kind whose keys name something in the launcher. Another system can share one that
/// here is this system's own, as when both have a quicklink with the same id. That one isn't meant.
fn of_keys<'a>(document: &'a Document, system: &str, kind: &str, links: &[QuickLink]) -> Vec<(&'a str, &'a str, &'a Value)> {
    let mut found = of_kind(document, system, kind);
    found.retain(|(key, path, _)| !path.starts_with(kind) || !is_own(key, links));
    found
}

/// A list whose items are shared one by one, in the order it was last put in. What has been added
/// elsewhere since comes after, the newest last, so every device has the same list.
fn in_order(document: &Document, items: Vec<(&str, &str, &Value)>, order: &str) -> Vec<String> {
    let mut items: Vec<(u64, &str)> = items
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

/// `settings` with every shared setting as `document` has it, and the rest as it was. A value this
/// version can't use leaves that one setting alone.
fn applied_on(system: &str, settings: &Settings, document: &Document) -> Settings {
    let default = Settings::default();
    let default_value = to_value(&default);
    let mut out = settings.clone();
    for (path, pointer) in scalars(system) {
        let Some(want) = document.entries.get(&path).or_else(|| default_value.pointer(&pointer)) else { continue };
        let mut value = to_value(&out);
        let Some(place) = value.pointer_mut(&pointer).filter(|place| *place != want) else { continue };
        *place = want.clone();
        let Ok(changed) = serde_json::from_value::<Settings>(value) else { continue };
        // A choice this version doesn't have is read as the default, which nobody chose.
        if want.is_string() && to_value(&changed).pointer(&pointer) != Some(want) {
            continue;
        }
        out = changed;
    }
    out.links = links(system, &out.links, &default.links, document);

    // What's hidden stays in the order it's in here, which nothing depends on.
    let hidden: Vec<&str> = of_keys(document, system, HIDDEN, &out.links).into_iter().filter(|(_, _, value)| **value == Value::Bool(true)).map(|(key, ..)| key).collect();
    out.hidden.retain(|key| hidden.contains(&key.as_str()));
    for key in hidden {
        if !out.hidden.iter().any(|other| other == key) {
            out.hidden.push(key.to_string());
        }
    }
    out.aliases = of_keys(document, system, ALIASES, &out.links).into_iter().filter_map(|(key, _, value)| Some((key.to_string(), value.as_str()?.to_string()))).collect();
    out.pinned = in_order(document, of_keys(document, system, PINNED, &out.links), &own(system, PINNED_ORDER));
    out.emoji.pinned = in_order(document, of_kind(document, system, EMOJI), EMOJI_ORDER);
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
    // A token pasted in the wrong box would pass for the name of a computer, be looked up as one and
    // stay in a file.
    if !host.contains('.') && host.len() >= 32 {
        return Err("That looks like a token. This is for your server's address, like https://sync.example.com.");
    }
    if !secure && !matches!(host, "127.0.0.1" | "localhost") {
        return Err("The address has to start with https://, so your token isn't sent in the clear.");
    }
    Ok(address)
}

/// Whether an address has the token in it, and so mustn't be kept or looked up.
pub fn has_token(address: &str, token: &str) -> bool {
    address.to_ascii_lowercase().contains(&token.to_ascii_lowercase())
}

/// A token as it's kept, together with the only server it's for. If Orbit stops halfway through
/// changing servers, the new token then can't go to the old one.
pub fn sealed_token(address: &str, token: &str) -> String {
    format!("{address}\n{token}")
}

/// The token of [`sealed_token`], if it's for the server at `address`.
pub fn opened_token<'a>(kept: &'a str, address: &str) -> Option<&'a str> {
    kept.split_once('\n').filter(|(server, _)| *server == address).map(|(_, token)| token)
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
    #[derive(Clone)]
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
            Device { system, memory: Memory::new(entries_on(system, &settings)), settings }
        }

        fn change(&mut self, now: u64, change: impl FnOnce(&mut Settings)) {
            change(&mut self.settings);
            self.memory.note_entries(entries_on(self.system, &self.settings), now);
        }

        /// Takes in what was fetched and gives what to send, if anything.
        fn take_in(&mut self, fetched: &Document) -> Option<Document> {
            let taken = self.memory.take_in_on(self.system, &self.settings, fetched);
            (self.settings, self.memory) = (taken.settings, taken.memory);
            taken.is_news.then_some(taken.document)
        }

        /// As if Orbit had been closed and opened again.
        fn restart(&mut self) {
            let kept: Memory = serde_json::from_str(&serde_json::to_string(&self.memory).unwrap()).unwrap();
            self.memory = kept.resumed_with(entries_on(self.system, &self.settings));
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
        assert_eq!(applied_on("windows", &Settings::default(), &Document::default()), Settings::default());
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
        assert_eq!(applied_on("windows", &s, &document), s);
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
        let mut again = Device { system: a.system, settings: a.settings.clone(), memory: kept.resumed_with(entries_on(a.system, &a.settings)) };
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
        // Changed with no connection, and then damaged, so only what sync remembers is left.
        a.change(150, |s| s.launcher.glass = false);
        a.settings = a.memory.restored_on(a.system, &Settings::default());
        a.restart();
        assert!(!a.memory.note_entries(entries_on(a.system, &a.settings), 200), "what's back isn't a change");
        a.sync(&mut server);
        b.sync(&mut server);
        assert!(!b.settings.launcher.glass, "what was waiting to be sent still was");
        assert_eq!(a.settings, b.settings);
        assert_eq!(Settings { launcher: shared.launcher.clone(), ..b.settings }, shared, "and nothing else has changed");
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
    fn a_choice_only_a_later_version_has_leaves_the_one_here() {
        let (mut a, _, _) = two();
        a.change(100, |s| s.icon_style = IconStyle::Amber);
        let text = r#"{"schema":2,"entries":{"icon_style":"neon"},"changed":{"icon_style":500}}"#;
        assert_eq!(a.take_in(&Document::parse(text.as_bytes()).unwrap()), None);
        assert_eq!(a.settings.icon_style, IconStyle::Amber);
        assert!(!a.memory.note_entries(entries_on(a.system, &a.settings), 900), "and isn't sent over it");
    }

    #[test]
    fn a_server_that_lost_its_document_gets_it_back() {
        let (mut pc, mut mac, mut server) = pc_and_mac();
        pc.change(100, |s| {
            s.appearance = Appearance::Dark;
            s.links = vec![link("wiki", "Wiki")];
            s.pinned = vec!["app:code".into(), "link:wiki".into()];
            s.aliases.insert("cmd:notes".into(), "n".into());
        });
        mac.change(110, |s| s.pinned = vec!["app:com.apple.Safari".into()]);
        for _ in 0..2 {
            pc.sync(&mut server);
            mac.sync(&mut server);
        }
        let (was, pc_was, mac_was) = (server.document.clone(), pc.settings.clone(), mac.settings.clone());
        for first_is_pc in [true, false] {
            let (mut pc, mut mac) = (pc.clone(), mac.clone());
            let mut server = Server::default();
            // Read, but the write never got there, and Orbit was closed. It still knows.
            let first = if first_is_pc { &mut pc } else { &mut mac };
            assert!(first.take_in(&server.document.clone()).is_some());
            first.restart();
            first.sync(&mut server);
            pc.sync(&mut server);
            mac.sync(&mut server);
            assert_eq!((&pc.settings, &mac.settings), (&pc_was, &mac_was));
            assert_eq!(server.document.changed, was.changed, "with both systems' own");
            let but_order = |document: &Document| document.entries.clone().into_iter().filter(|(path, _)| !path.ends_with(PINNED_ORDER)).collect::<Entries>();
            assert_eq!(but_order(&server.document), but_order(&was));
        }
    }

    #[test]
    fn a_server_that_went_back_to_an_older_copy_is_brought_up_to_date() {
        let (mut a, mut b, mut server) = two();
        a.change(100, |s| {
            s.launcher.max_visible_rows = 5;
            s.links.push(link("old", "Old"));
        });
        a.sync(&mut server);
        let backup = server.document.clone();
        b.sync(&mut server);
        b.change(200, |s| {
            s.launcher.max_visible_rows = 9;
            s.links.pop();
            s.icon_style = IconStyle::Amber;
        });
        b.sync(&mut server);
        a.sync(&mut server);
        let wanted = b.settings.clone();
        server.document = backup;
        a.sync(&mut server);
        b.sync(&mut server);
        assert_eq!((&a.settings, &b.settings), (&wanted, &wanted), "a deleted link stays deleted too");
    }

    #[test]
    fn settings_that_came_in_before_a_crash_are_not_a_change_made_here() {
        let (mut a, mut b, mut server) = two();
        a.change(100, |s| s.launcher.max_visible_rows = 5);
        a.sync(&mut server);
        let taken = b.memory.take_in_on(b.system, &b.settings, &server.document);
        b.memory.expect(&taken);
        let before = b.clone();
        // In the file, but Orbit stopped before it wrote down that they were.
        b.settings = taken.settings;
        b.restart();
        assert!(!b.memory.note_entries(entries_on(b.system, &b.settings), 900));
        // Meanwhile it was changed again, which mustn't be undone.
        a.change(200, |s| s.launcher.max_visible_rows = 9);
        a.sync(&mut server);
        b.sync(&mut server);
        assert_eq!(b.settings.launcher.max_visible_rows, 9);
        // Or it stopped before they were in the file.
        let mut b = before;
        b.restart();
        assert!(!b.memory.note_entries(entries_on(b.system, &b.settings), 900));
        b.sync(&mut server);
        assert_eq!(b.settings.launcher.max_visible_rows, 9);
    }

    #[test]
    fn a_change_after_taking_one_in_wins_though_nothing_was_sent_yet() {
        let (mut a, mut b, mut server) = two();
        a.change(1_000_000, |s| s.launcher.max_visible_rows = 5);
        a.sync(&mut server);
        b.change(10, |s| s.launcher.glass = false);
        assert!(b.take_in(&server.document.clone()).is_some(), "but the write never got there");
        b.change(20, |s| s.launcher.max_visible_rows = 9);
        b.sync(&mut server);
        assert_eq!(b.settings.launcher.max_visible_rows, 9);
    }

    #[test]
    fn quicklinks_made_apart_with_the_same_name_are_both_kept() {
        let docs = |url: &str| QuickLink { url: url.into(), ..link("link-docs", "Docs") };
        for offline in [false, true] {
            let (mut a, mut b, mut server) = two();
            if offline {
                a.sync(&mut server);
                b.sync(&mut server);
            }
            a.change(100, |s| s.links.push(docs("https://one.example")));
            b.change(200, |s| {
                s.links.push(docs("https://two.example"));
                s.pinned = vec!["link:link-docs".into()];
                s.aliases.insert("link:link-docs".into(), "d".into());
            });
            if !offline {
                b.memory = Memory::new(entries_on(b.system, &b.settings));
            }
            for _ in 0..2 {
                a.sync(&mut server);
                b.sync(&mut server);
            }
            assert_eq!(a.settings, Settings { links: a.settings.links.clone(), ..b.settings.clone() });
            for device in [&a, &b] {
                let mut all: Vec<(&str, &str)> = device.settings.links.iter().skip(1).map(|link| (link.id.as_str(), link.url.as_str())).collect();
                all.sort();
                assert_eq!(all, [("link-docs", "https://one.example"), ("link-docs-2", "https://two.example")]);
                assert_eq!(device.settings.pinned, ["link:link-docs-2"], "what was about it still is");
                assert_eq!(device.settings.aliases, BTreeMap::from([("link:link-docs-2".to_string(), "d".to_string())]));
            }
        }
        // The same link made twice is one, and so is one whose address was changed.
        let (mut a, mut b, mut server) = two();
        a.change(100, |s| s.links.push(docs("https://one.example")));
        b.change(200, |s| s.links.push(docs("https://one.example")));
        a.sync(&mut server);
        b.sync(&mut server);
        b.change(300, |s| s.links[1].url = "https://three.example".into());
        b.sync(&mut server);
        a.sync(&mut server);
        assert_eq!((a.settings.links.len(), a.settings.links[1].url.as_str()), (2, "https://three.example"));
    }

    #[test]
    fn what_another_system_says_of_its_own_link_is_not_about_the_one_here() {
        let (mut pc, mut mac, mut server) = pc_and_mac();
        pc.change(100, |s| s.links.push(QuickLink { url: r"C:\Docs".into(), ..link("docs", "Docs") }));
        mac.change(110, |s| {
            s.links.push(link("docs", "Docs"));
            s.pinned = vec!["link:docs".into()];
        });
        pc.sync(&mut server);
        mac.sync(&mut server);
        pc.sync(&mut server);
        assert!(pc.settings.pinned.is_empty());
        pc.change(200, |s| s.pinned = vec!["link:docs".into()]);
        pc.sync(&mut server);
        pc.change(300, |s| s.pinned.clear());
        pc.sync(&mut server);
        mac.sync(&mut server);
        assert!(pc.settings.pinned.is_empty(), "taken off here, it stays off");
        assert_eq!(mac.settings.pinned, ["link:docs"], "and stays where it was meant");
    }

    /// Each device's quicklinks but the first one, by address.
    fn addresses(device: &Device) -> Vec<&str> {
        let mut all: Vec<&str> = device.settings.links.iter().skip(1).map(|link| link.url.as_str()).collect();
        all.sort();
        all
    }

    #[test]
    fn a_web_link_and_a_folder_with_the_same_name_are_both_kept() {
        let docs = |url: &str| QuickLink { url: url.into(), ..link("link-docs", "Docs") };
        for folder_first in [false, true] {
            let (mut a, mut b, mut server) = (Device::on("windows", Settings::default()), Device::on("windows", Settings::default()), Server::default());
            a.change(100, |s| s.links.push(docs("https://one.example")));
            b.change(200, |s| s.links.push(docs(r"C:\Docs")));
            if folder_first {
                b.sync(&mut server);
            }
            for _ in 0..2 {
                a.sync(&mut server);
                b.sync(&mut server);
            }
            assert_eq!((addresses(&a), addresses(&b)), (vec![r"C:\Docs", "https://one.example"], vec![r"C:\Docs", "https://one.example"]));
        }
        // An address changed from one kind to the other is still the same link.
        let (mut a, mut b, mut server) = (Device::on("windows", Settings::default()), Device::on("windows", Settings::default()), Server::default());
        a.change(100, |s| s.links.push(docs("https://one.example")));
        a.sync(&mut server);
        b.sync(&mut server);
        for (at, url) in [(200, r"C:\Docs"), (300, "https://two.example")] {
            b.change(at, |s| s.links[1].url = url.into());
            b.sync(&mut server);
            a.sync(&mut server);
            assert_eq!((addresses(&a), a.settings.links[1].id.as_str()), (vec![url], "link-docs"));
        }
    }

    #[test]
    fn deleting_one_link_leaves_another_of_that_name_elsewhere() {
        let docs = |url: &str| QuickLink { url: url.into(), ..link("link-docs", "Docs") };
        for url in ["https://mine.example", r"C:\Docs"] {
            for connects_later in [false, true] {
                let (mut a, mut b) = (Device::on("windows", Settings::default()), Device::on("windows", Settings::default()));
                let mut server = Server::default();
                if !connects_later {
                    b.sync(&mut server);
                }
                a.change(100, |s| s.links.push(docs(if url.starts_with('C') { r"D:\Other" } else { "https://other.example" })));
                a.sync(&mut server);
                a.change(500, |s| s.links.truncate(1));
                a.sync(&mut server);
                b.change(400, |s| {
                    s.links.push(docs(url));
                    s.pinned = vec!["link:link-docs".into()];
                });
                if connects_later {
                    b.memory = Memory::new(entries_on(b.system, &b.settings));
                }
                for _ in 0..3 {
                    b.sync(&mut server);
                    a.sync(&mut server);
                }
                assert_eq!((addresses(&a), addresses(&b)), (vec![url], vec![url]));
                assert_eq!((&a.settings.pinned, &b.settings.pinned), (&vec!["link:link-docs-2".to_string()], &vec!["link:link-docs-2".to_string()]));
            }
        }
    }

    #[test]
    fn an_address_changed_later_is_not_hidden_by_one_made_a_folder_before() {
        let docs = |url: &str| QuickLink { url: url.into(), ..link("link-docs", "Docs") };
        for (first, second) in [("https://one.example", r"C:\Docs"), (r"C:\Docs", "https://one.example")] {
            for b_is_first in [false, true] {
                let (mut a, mut b, mut server) = (Device::on("windows", Settings::default()), Device::on("windows", Settings::default()), Server::default());
                a.change(100, |s| s.links.push(docs(first)));
                a.sync(&mut server);
                b.sync(&mut server);
                // B changes its kind, and A, later, only where it goes.
                let later = if first.starts_with('C') { r"C:\New" } else { "https://new.example" };
                b.change(200, |s| s.links[1].url = second.into());
                a.change(250, |s| s.links[1].url = later.into());
                if b_is_first {
                    b.sync(&mut server);
                }
                for _ in 0..3 {
                    a.sync(&mut server);
                    b.sync(&mut server);
                }
                assert_eq!(addresses(&a), addresses(&b));
                assert!(addresses(&a).contains(&later), "{:?}", addresses(&a));
                assert!(addresses(&a).len() <= 2);
            }
        }
    }

    /// Three devices do things to quicklinks of one name in a random order, with lost answers, lost
    /// documents and restarts. However it goes, they settle, and agree.
    #[test]
    fn quicklinks_of_one_name_always_settle() {
        const URLS: [&str; 5] = ["https://one.example", "https://two.example", "https://three.example", "C:\\One", "D:\\Two"];
        for seed in 1..=150_u64 {
            let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let mut pick = |below: usize| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state % below as u64) as usize
            };
            let mut devices = ["windows", "windows", "macos"].map(|system| Device::on(system, Settings::default()));
            let mut server = Server::default();
            let mut lost = Document::default();
            for step in 0..14_u64 {
                let device = &mut devices[pick(3)];
                let (now, url, which) = (100 + step * 10 - pick(30) as u64, URLS[pick(URLS.len())], pick(3));
                match pick(12) {
                    0..=2 => device.change(now, |s| {
                        if !s.links.iter().any(|link| link.id == "link-docs") {
                            s.links.push(QuickLink { url: url.into(), ..link("link-docs", "Docs") });
                        }
                    }),
                    3..=4 => device.change(now, |s| s.links.iter_mut().skip(1 + which).take(1).for_each(|link| link.url = url.into())),
                    5 => device.change(now, |s| {
                        if s.links.len() > 1 + which {
                            s.links.remove(1 + which);
                        }
                    }),
                    6 => device.restart(),
                    // Its answer never came.
                    7 => {
                        if let Some(document) = device.take_in(&server.document.clone()) {
                            server.document = document;
                        }
                    }
                    8 if step % 5 == 0 => server.document = std::mem::replace(&mut lost, server.document.clone()),
                    _ => device.sync(&mut server),
                }
            }
            for _ in 0..3 {
                devices.iter_mut().for_each(|device| device.sync(&mut server));
            }
            let settled = (server.document.clone(), devices.each_ref().map(|device| device.settings.clone()));
            for _ in 0..2 {
                devices.iter_mut().for_each(|device| device.sync(&mut server));
            }
            assert_eq!(settled, (server.document.clone(), devices.each_ref().map(|device| device.settings.clone())), "seed {seed}");
            assert_eq!(addresses(&devices[0]), addresses(&devices[1]), "seed {seed}");
        }
    }

    #[test]
    fn a_folder_link_given_a_web_address_leaves_another_systems_link_alone() {
        let docs = |url: &str| QuickLink { url: url.into(), ..link("link-docs", "Docs") };
        let (mut pc, mut mac, mut server) = pc_and_mac();
        pc.change(100, |s| s.links.push(docs(r"C:\Docs")));
        mac.change(110, |s| s.links.push(docs("https://mac.example")));
        for _ in 0..2 {
            pc.sync(&mut server);
            mac.sync(&mut server);
        }
        assert_eq!((addresses(&pc), addresses(&mac)), (vec![r"C:\Docs"], vec!["https://mac.example"]));
        pc.change(200, |s| s.links[1].url = "https://pc.example".into());
        for _ in 0..2 {
            pc.sync(&mut server);
            mac.sync(&mut server);
        }
        assert_eq!((addresses(&pc), addresses(&mac)), (vec!["https://mac.example", "https://pc.example"], vec!["https://mac.example", "https://pc.example"]));
    }

    #[test]
    fn quicklinks_made_apart_are_both_kept_though_one_of_that_name_was_deleted() {
        let docs = |url: &str| QuickLink { url: url.into(), ..link("link-docs", "Docs") };
        let (mut a, mut b, mut server) = two();
        a.change(100, |s| s.links.push(docs("https://old.example")));
        a.sync(&mut server);
        b.sync(&mut server);
        a.change(200, |s| s.links.truncate(1));
        a.sync(&mut server);
        b.sync(&mut server);
        a.change(300, |s| s.links.push(docs("https://one.example")));
        b.change(400, |s| s.links.push(docs("https://two.example")));
        a.restart();
        b.restart();
        for _ in 0..2 {
            a.sync(&mut server);
            b.sync(&mut server);
        }
        assert_eq!((addresses(&a), addresses(&b)), (vec!["https://one.example", "https://two.example"], vec!["https://one.example", "https://two.example"]));
        // Deleted and made again on one device is a change to the one there was.
        a.change(500, |s| s.links.retain(|link| link.id != "link-docs"));
        a.change(600, |s| s.links.push(docs("https://three.example")));
        a.sync(&mut server);
        b.sync(&mut server);
        assert_eq!(addresses(&b), ["https://three.example", "https://two.example"]);
    }

    #[test]
    fn a_newer_or_damaged_document_is_left_alone() {
        assert_eq!(Document::parse(br#"{"schema":3,"entries":[]}"#), Err(Unreadable::Newer));
        assert_eq!(Document::parse(br#"{"schema":2,"entries":[]}"#), Err(Unreadable::Damaged));
        assert_eq!(Document::parse(br#"{"schema":2}"#), Err(Unreadable::Damaged), "that isn't an empty one");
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
        pc.memory = serde_json::from_value::<Memory>(json!({"seen": {"pinned": ["cmd:notes"]}, "dirty": {"pinned": 5}})).unwrap().resumed_with(entries_on(pc.system, &pc.settings));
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
    fn a_token_is_never_taken_for_an_address_or_sent_to_another_server() {
        let token = "aB3_-".repeat(9);
        for typed in [token.clone(), format!("https://{token}/"), format!("{token}:443")] {
            assert!(server_address(&typed).is_err(), "{typed}");
        }
        assert!(server_address("my-nas").is_ok());
        assert!(has_token(&format!("https://example.com/{token}"), &token) && has_token(&format!("https://{}.example", token.to_lowercase()), &token));
        assert!(!has_token("https://sync.example.com", &token));
        let kept = sealed_token("https://sync.example.com", &token);
        assert_eq!(opened_token(&kept, "https://sync.example.com"), Some(token.as_str()));
        assert_eq!(opened_token(&kept, "https://old.example.com"), None);
        assert_eq!(opened_token(&token, "https://sync.example.com"), None);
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
