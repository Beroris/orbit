//! Spotlight, a Spotify player for Windows, through its own Remote control: a small web server
//! it runs on this PC once Remote control is on in its Settings. Orbit reads the key from
//! Spotlight's settings file on this PC, so there's nothing to paste, and only ever talks to
//! 127.0.0.1. Nothing is kept on disk.

use crate::http;
use crate::util::SendHwnd;
use orbit_core::extension::{ActionKind, Item, ItemAction, Message};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

/// Spotlight's Remote control port.
const PORT: u16 = 4128;
/// How long a search waits for more typing before it asks.
const SETTLE: Duration = Duration::from_millis(220);
/// The newest search asked for, so an older one still settling is dropped.
static NEWEST: AtomicU64 = AtomicU64::new(0);

fn local_appdata() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").filter(|dir| !dir.is_empty()).map(PathBuf::from)
}

/// Whether Spotlight is installed for this Windows account, where its installer puts it, or has
/// run here and kept its settings.
pub fn installed() -> bool {
    let Some(local) = local_appdata() else { return false };
    local.join("Programs").join("Spotlight").join("Spotlight.exe").is_file() || local.join("Spotlight").join("config.json").is_file()
}

/// Where Spotlight's Remote control stands.
#[derive(Debug, PartialEq)]
pub enum Remote {
    /// On, with its key.
    On(String),
    /// Spotlight is there, but Remote control is off in its Settings.
    Off,
    /// Spotlight's settings can't be found or read.
    Missing,
}

pub fn remote_state() -> Remote {
    let Some(path) = local_appdata().map(|local| local.join("Spotlight").join("config.json")) else { return Remote::Missing };
    match std::fs::read_to_string(path) {
        Ok(text) => remote_from_config(&text),
        Err(_) => Remote::Missing,
    }
}

fn remote_from_config(text: &str) -> Remote {
    let Ok(config) = serde_json::from_str::<Value>(text.trim_start_matches('\u{FEFF}')) else { return Remote::Missing };
    let on = config.get("remote_control").and_then(Value::as_bool).unwrap_or(false);
    let key = config.get("remote_key").and_then(Value::as_str).unwrap_or("").trim();
    if on && !key.is_empty() { Remote::On(key.to_string()) } else { Remote::Off }
}

/// Calls one of Spotlight's tools and gives back its answer.
fn call(tool: &str, arguments: Value) -> Result<Value, String> {
    let key = match remote_state() {
        Remote::On(key) => key,
        Remote::Off => return Err("Turn on Remote control in Spotlight\u{2019}s Settings, so Orbit can reach it.".into()),
        Remote::Missing => return Err("Spotlight isn\u{2019}t set up on this PC. Open it once and sign in.".into()),
    };
    let body = arguments.to_string();
    let headers = [format!("Authorization: Bearer {key}"), "Content-Type: application/json".to_string()];
    let answer = http::request("POST", &format!("http://127.0.0.1:{PORT}/api/tool/{tool}"), &headers, Some(body.as_bytes()), 20_000, 2 * 1024 * 1024).map_err(|why| match why {
        http::Failure::Unreachable => "Spotlight isn\u{2019}t running, or its Remote control is off. Open Spotlight and try again.".to_string(),
        _ => "Spotlight sent something Orbit couldn\u{2019}t read.".to_string(),
    })?;
    let value: Value = serde_json::from_slice(&answer.body).unwrap_or(Value::Null);
    match answer.status {
        200 => Ok(value),
        401 => Err("Spotlight didn\u{2019}t accept its key. Turn Remote control off and on again in its Settings.".into()),
        _ => Err(value.get("error").and_then(Value::as_str).map_or_else(|| format!("Spotlight answered {}.", answer.status), |error| error.chars().take(200).collect())),
    }
}

fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

fn callback(title: &str, id: String, icon: &str) -> ItemAction {
    ItemAction { title: title.into(), kind: ActionKind::Callback(id), shortcut: None, icon: Some(icon.into()) }
}

fn copy(title: &str, text: String) -> ItemAction {
    ItemAction { title: title.into(), kind: ActionKind::Copy(text), shortcut: None, icon: Some("link".into()) }
}

/// `spotify:track:abc` as `https://open.spotify.com/track/abc`.
fn web_link(uri: &str) -> Option<String> {
    let mut parts = uri.split(':');
    (parts.next() == Some("spotify")).then_some(())?;
    let (kind, id) = (parts.next()?, parts.next()?);
    Some(format!("https://open.spotify.com/{kind}/{id}"))
}

/// The rows for a search's answer, under a heading for each kind.
fn search_items(answer: &Value) -> Vec<Item> {
    let mut items = Vec::new();
    for (key, section, kind) in [("your_playlists", "Your playlists", "playlist"), ("songs", "Songs", "song"), ("artists", "Artists", "artist"), ("albums", "Albums", "album"), ("playlists", "Playlists", "playlist")] {
        for entry in answer.get(key).and_then(Value::as_array).into_iter().flatten() {
            let (name, uri) = (str_of(entry, "name"), str_of(entry, "uri"));
            if name.trim().is_empty() || uri.is_empty() {
                continue;
            }
            let by = str_of(entry, "by");
            let subtitle = match (kind, str_of(entry, "album")) {
                ("song", album) if !album.is_empty() && !by.is_empty() => format!("{by} \u{00B7} {album}"),
                _ => by.to_string(),
            };
            let mut actions = vec![callback("Play", format!("play:{uri}"), "play")];
            if kind == "song" {
                actions.push(callback("Play Next", format!("next:{uri}"), "add"));
                actions.push(callback("Add to Queue", format!("queue:{uri}"), "add"));
            }
            if let Some(link) = web_link(uri) {
                actions.push(copy("Copy Link", link));
            }
            items.push(Item { id: uri.to_string(), title: name.to_string(), subtitle, section: section.into(), actions, ..Item::default() });
        }
    }
    items
}

/// What's playing, and the controls for it.
/// What's playing, as the row shown before anything is typed, with what's up next beside it.
fn now_item(now: &Value) -> Option<Item> {
    let song = str_of(now, "song");
    let playing = now.get("playing").and_then(Value::as_bool).unwrap_or(false);
    if song.is_empty() {
        return None;
    }
    let artists: Vec<&str> = now.get("artists").and_then(Value::as_array).map(|list| list.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let album = str_of(now, "album");
    let subtitle = [artists.join(", "), album.to_string()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" \u{00B7} ");
    let (position, length) = (str_of(now, "position"), str_of(now, "length"));
    let mut detail = format!("{song}\n{subtitle}\n");
    if !position.is_empty() {
        detail.push_str(&format!("\n{position} of {length}{}", if playing { "" } else { ", paused" }));
    }
    if let Some(device) = now.get("device").and_then(Value::as_str).filter(|device| !device.is_empty()) {
        detail.push_str(&format!("\nPlaying on {device}"));
    }
    if let Some(volume) = now.get("volume").and_then(Value::as_i64) {
        detail.push_str(&format!("\nVolume {volume}%"));
    }
    let next: Vec<&str> = now.get("next_up").and_then(Value::as_array).map(|list| list.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    if !next.is_empty() {
        detail.push_str("\n\nUp next\n");
        for line in next {
            detail.push_str(&format!("\u{2022} {line}\n"));
        }
    }
    let mut actions = vec![callback(if playing { "Pause" } else { "Play" }, "play_pause".into(), if playing { "clock" } else { "play" })];
    if let Some(link) = web_link(str_of(now, "uri")) {
        actions.push(copy("Copy Song Link", link));
    }
    Some(Item {
        id: "now".into(),
        title: song.to_string(),
        subtitle,
        accessory: if position.is_empty() { String::new() } else { format!("{position} / {length}") },
        section: if playing { "Playing" } else { "Paused" }.into(),
        actions,
        detail,
        ..Item::default()
    })
}

/// The list before anything is typed: a word on what to do, and what's playing.
fn resting_items(now: &Value) -> Vec<Item> {
    let hint = Item { id: "hint".into(), title: "Type a song, artist, album or playlist".into(), subtitle: "Enter plays it. Ctrl+K adds a song to the queue".into(), ..Item::default() };
    std::iter::once(hint).chain(now_item(now)).collect()
}

/// One of the controls that are commands of their own in the launcher's search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    PlayPause,
    Next,
    Previous,
    Like,
    Shuffle,
    Repeat,
    /// Up or down by this many points.
    Volume(i32),
}

/// What to tell Spotlight for a control, given what it says is playing now, and what to say once
/// it's done. Like, shuffle and repeat go the other way from how they stand.
fn control_action(control: Control, now: &Value) -> (&'static str, &'static str) {
    let flag = |key: &str| now.get(key).and_then(Value::as_bool).unwrap_or(false);
    match control {
        Control::PlayPause => ("play_pause", ""),
        Control::Next => ("next", ""),
        Control::Previous => ("previous", ""),
        Control::Like if flag("liked") => ("unlike", "Taken out of Liked Songs"),
        Control::Like => ("like", "Added to Liked Songs"),
        Control::Shuffle if flag("shuffle") => ("shuffle_off", "Shuffle is off"),
        Control::Shuffle => ("shuffle_on", "Shuffle is on"),
        Control::Repeat => match str_of(now, "repeat") {
            "off" | "" => ("repeat_list", "Repeating the list"),
            "list" | "context" | "repeat_list" => ("repeat_song", "Repeating this song"),
            _ => ("repeat_off", "Repeat is off"),
        },
        Control::Volume(_) => ("", ""),
    }
}

/// What's playing in a few words, for the line the launcher shows after play, pause or a skip.
fn playing_words(now: &Value) -> String {
    let song = str_of(now, "song");
    let playing = now.get("playing").and_then(Value::as_bool).unwrap_or(false);
    let artist = now.get("artists").and_then(Value::as_array).and_then(|list| list.first()).and_then(Value::as_str).unwrap_or("");
    match (song.is_empty(), playing, artist.is_empty()) {
        (true, _, _) => "Nothing is playing".into(),
        (false, false, _) => format!("Paused: {song}"),
        (false, true, true) => format!("Playing {song}"),
        (false, true, false) => format!("Playing {song} by {artist}"),
    }
}

/// What's playing, when Spotlight said so in its answer to a control, which saves asking.
fn told(answer: &Value) -> Option<&Value> {
    answer.get("now").filter(|now| now.get("song").is_some_and(Value::is_string))
}

fn do_control(control: Control) -> Result<String, String> {
    let now = || call("now_playing", json!({}));
    match control {
        Control::Volume(change) => {
            let answer = call("set_volume", json!({ "change": change }))?;
            let volume = answer.get("volume").and_then(Value::as_i64).or_else(|| now().ok().and_then(|now| now.get("volume").and_then(Value::as_i64)));
            Ok(volume.map_or_else(|| "Volume changed".to_string(), |volume| format!("Volume {volume}%")))
        }
        Control::PlayPause | Control::Next | Control::Previous => {
            // Nothing needs knowing first, so it's told at once.
            let answer = call("control", json!({ "action": control_action(control, &Value::Null).0 }))?;
            if let Some(now) = told(&answer) {
                return Ok(playing_words(now));
            }
            // Spotify takes a moment to say what changed.
            std::thread::sleep(Duration::from_millis(350));
            Ok(now().map(|now| playing_words(&now)).unwrap_or_default())
        }
        Control::Like | Control::Shuffle | Control::Repeat => {
            let (action, said) = control_action(control, &now()?);
            call("control", json!({ "action": action }))?;
            Ok(said.to_string())
        }
    }
}

/// What the launcher says while a control is on its way to Spotlight.
pub const TELLING: &str = "Telling Spotlight\u{2026}";

/// How many controls are waiting for Spotlight or being done by it.
static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

/// One of them, until it's done, however it ends.
struct Flight;

impl Drop for Flight {
    fn drop(&mut self) {
        IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Whether Spotlight still has a control to do. A key held down adds no more until it hasn't.
pub fn in_flight() -> bool {
    IN_FLIGHT.load(Ordering::SeqCst) > 0
}

/// Something to tell Spotlight, waiting its turn.
type Job = Box<dyn FnOnce() + Send>;

/// The way to the one thread that tells Spotlight what to do, once there is one. One thing at a
/// time and in the order asked for: shuffle, repeat and like read how things stand and then
/// change it, so two at once would both read the same, and Like after Next, or after a song
/// chosen from the list, is for the song that's then playing.
static QUEUE: Mutex<Option<std::sync::mpsc::Sender<Job>>> = Mutex::new(None);

/// Has `job` done after any asked for before it. False if there's no thread to do it on.
fn in_turn(mut job: Job) -> bool {
    let mut queue = QUEUE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(to) = queue.as_ref() {
        match to.send(job) {
            Ok(()) => return true,
            Err(back) => job = back.0,
        }
    }
    // The first, or the thread has gone: a new one, which then waits for the next.
    let (to, from) = std::sync::mpsc::channel::<Job>();
    let _ = to.send(job);
    let started = std::thread::Builder::new().name("orbit-spotlight".into()).spawn(move || {
        for job in from {
            job();
        }
    });
    *queue = started.is_ok().then_some(to);
    started.is_ok()
}

/// Does a control, after any that were asked for before it. What went wrong is always told, as
/// `message` with the words posted to `main`. What it did is told only when `opening` isn't 0,
/// and is posted with that number, which is the launcher's count of the times it has opened: it's
/// worth showing only while the launcher that asked is still open. It may have nothing to say,
/// which takes down the launcher's word that Spotlight was being told.
pub fn control(control: Control, opening: isize, main: SendHwnd, message: u32) {
    IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
    let flight = Flight;
    let done = in_turn(Box::new(move || {
        let _flight = flight;
        let (said, opening) = match do_control(control) {
            Ok(said) if opening != 0 => (said, opening),
            Ok(_) => return,
            Err(why) => (why, 0),
        };
        main.post(message, crate::util::box_for_post(said), opening);
    }));
    if !done {
        main.post(message, crate::util::box_for_post("Couldn\u{2019}t tell Spotlight. Try again.".to_string()), 0);
    }
}

/// Answers a search of one of Spotlight's lists, on a thread of its own.
pub fn search(command: &str, id: u64, query: &str, post: impl FnOnce(Message) + Send + 'static) {
    NEWEST.store(id, Ordering::SeqCst);
    let (command, query) = (command.to_string(), query.trim().to_string());
    let _ = std::thread::Builder::new().name("orbit-spotlight".into()).spawn(move || {
        if command == "play" && !query.is_empty() {
            // Typing settles before Spotify is asked, so each key doesn't make a search.
            std::thread::sleep(SETTLE);
            if NEWEST.load(Ordering::SeqCst) != id {
                return;
            }
        }
        post(answer(&command, id, &query));
    });
}

fn answer(command: &str, id: u64, query: &str) -> Message {
    let said = if command == "play" && !query.is_empty() {
        call("search", json!({ "query": query })).map(|found| (search_items(&found), "Nothing on Spotify matches that"))
    } else {
        call("now_playing", json!({})).map(|now| (resting_items(&now), "Nothing is playing"))
    };
    match said {
        Ok((items, empty)) => {
            Message::Items { id, items, empty: Some(empty.into()), filters: Vec::new() }
        }
        Err(message) => Message::Error { id, message },
    }
}

/// What a hidden preview shows: a saved answer from Spotlight, never asked for.
pub fn preview(command: &str, id: u64, query: &str, saved: &str) -> Message {
    let value: Value = serde_json::from_str(saved).unwrap_or(Value::Null);
    let items = if command == "play" && !query.trim().is_empty() { search_items(&value) } else { resting_items(&value) };
    Message::Items { id, items, empty: Some("Nothing is playing".into()), filters: Vec::new() }
}

/// An item's callback: play, queue or a control. Playing closes the launcher; a control shows
/// what's playing again. It takes its turn with the controls that are commands of their own.
pub fn action(command: &str, action: &str, id: u64, query: &str, post: impl FnOnce(Message) + Send + 'static) {
    let (command, action, query) = (command.to_string(), action.to_string(), query.to_string());
    in_turn(Box::new(move || {
        let done = |message: &str, close: bool| Message::Done { id, message: Some(message.to_string()), close };
        let said = if let Some(uri) = action.strip_prefix("play:") {
            // Playing is its own answer: the launcher just goes.
            call("play", json!({ "query": uri })).map(|_| Message::Done { id, message: None, close: true })
        } else if let Some(uri) = action.strip_prefix("next:") {
            call("add_to_queue", json!({ "query": uri, "next": true })).map(|_| done("Plays next", false))
        } else if let Some(uri) = action.strip_prefix("queue:") {
            call("add_to_queue", json!({ "query": uri })).map(|_| done("Added to the queue", false))
        } else if let Some(change) = action.strip_prefix("volume:").and_then(|change| change.parse::<i32>().ok()) {
            call("set_volume", json!({ "change": change })).map(|_| answer(&command, id, &query))
        } else {
            call("control", json!({ "action": action })).map(|_| {
                // Spotify takes a moment to say what changed.
                std::thread::sleep(Duration::from_millis(350));
                answer(&command, id, &query)
            })
        };
        post(said.unwrap_or_else(|message| Message::Error { id, message }));
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_control_answers_saves_asking_again() {
        let answer = json!({"done": "Skipped 1", "now": {"song": "Lie", "playing": true, "artists": ["NF"]}});
        assert_eq!(told(&answer).map(playing_words).as_deref(), Some("Playing Lie by NF"));
        // An older Spotlight says only that it's done, so it's asked.
        assert!(told(&json!({"done": "Paused"})).is_none());
        assert!(told(&json!({"now": "Lie"})).is_none());
        assert!(told(&Value::Null).is_none());
    }

    #[test]
    fn remote_control_is_read_from_spotlights_settings() {
        assert_eq!(remote_from_config(r#"{"remote_control":true,"remote_key":"abc"}"#), Remote::On("abc".into()));
        assert_eq!(remote_from_config(r#"{"remote_control":false,"remote_key":"abc"}"#), Remote::Off);
        assert_eq!(remote_from_config(r#"{"remote_control":true,"remote_key":""}"#), Remote::Off);
        assert_eq!(remote_from_config("not json"), Remote::Missing);
    }

    #[test]
    fn search_answers_become_sections() {
        let answer = json!({
            "songs": [{"album": "Perception", "by": "NF", "name": "Let You Down", "uri": "spotify:track:52okn5MNA47tk87PeZJLEL"}],
            "artists": [{"by": "", "name": "NF", "uri": "spotify:artist:6fOMl44jA4Sp5b9PpYCkzz"}],
            "your_playlists": [{"name": "NF", "uri": "spotify:playlist:68MMF3eEqByxNsTeW7l6YB"}],
        });
        let items = search_items(&answer);
        let sections: Vec<&str> = items.iter().map(|item| item.section.as_str()).collect();
        assert_eq!(sections, ["Your playlists", "Songs", "Artists"], "your own first");
        assert_eq!(items[1].subtitle, "NF \u{00B7} Perception");
        assert_eq!(items[1].actions.len(), 4, "play, play next, queue, copy link");
        assert_eq!(items[2].actions.len(), 2, "an artist can't be queued");
        assert!(matches!(&items[1].actions[0].kind, ActionKind::Callback(id) if id == "play:spotify:track:52okn5MNA47tk87PeZJLEL"));
    }

    #[test]
    fn now_playing_shows_the_song_and_what_comes_next() {
        let now = json!({"song": "Lie", "artists": ["NF"], "album": "Perception", "playing": true, "position": "1:24", "length": "3:29", "next_up": ["Remember This – NF"], "volume": 80, "uri": "spotify:track:07FkzikE6FuHIa8Ma7zJGc"});
        let items = resting_items(&now);
        assert_eq!(items[1].title, "Lie", "after the word on what to do");
        assert!(items[1].detail.contains("Up next"));
        assert!(items[1].detail.contains("Remember This"));
        assert_eq!(resting_items(&json!({})).len(), 1, "nothing playing leaves the hint");
    }

    #[test]
    fn controls_go_the_other_way_from_how_things_stand() {
        let now = json!({"song": "Lie", "artists": ["NF"], "playing": true, "liked": true, "shuffle": false, "repeat": "off"});
        assert_eq!(control_action(Control::Like, &now), ("unlike", "Taken out of Liked Songs"));
        assert_eq!(control_action(Control::Like, &json!({})).0, "like");
        assert_eq!(control_action(Control::Shuffle, &now), ("shuffle_on", "Shuffle is on"));
        assert_eq!(control_action(Control::Repeat, &now).0, "repeat_list");
        assert_eq!(control_action(Control::Repeat, &json!({"repeat": "list"})).0, "repeat_song");
        assert_eq!(control_action(Control::Repeat, &json!({"repeat": "song"})).0, "repeat_off");
        assert_eq!(playing_words(&now), "Playing Lie by NF");
        assert_eq!(playing_words(&json!({"song": "Lie", "playing": false})), "Paused: Lie");
        assert_eq!(playing_words(&json!({})), "Nothing is playing");
    }

    /// Asks the Spotlight running on this PC what's playing and searches it, without playing
    /// anything. Run by hand: `cargo test -p orbit-windows real_spotlight -- --ignored --nocapture`.
    #[test]
    #[ignore = "asks the Spotlight on this PC"]
    fn real_spotlight_answers() {
        for (command, query) in [("play", ""), ("play", "nf")] {
            match answer(command, 1, query) {
                Message::Items { items, .. } => println!("{command}: {} rows, first {:?}", items.len(), items.first().map(|item| &item.title)),
                Message::Error { message, .. } => panic!("{command}: {message}"),
                _ => panic!("expected items"),
            }
        }
    }

    #[test]
    fn links_are_made_from_uris() {
        assert_eq!(web_link("spotify:track:abc").as_deref(), Some("https://open.spotify.com/track/abc"));
        assert_eq!(web_link("https://x"), None);
    }
}
