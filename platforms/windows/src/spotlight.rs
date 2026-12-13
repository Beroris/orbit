//! Spotlight, a Spotify player for Windows, through its own Remote control: a small web server
//! it runs on this PC once Remote control is on in its Settings. Orbit reads the key from
//! Spotlight's settings file on this PC, so there's nothing to paste, and only ever talks to
//! 127.0.0.1. Nothing is kept on disk.

use crate::http;
use orbit_core::extension::{ActionKind, Item, ItemAction, Message};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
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
fn player_items(now: &Value, query: &str) -> Vec<Item> {
    let mut items = Vec::new();
    let song = str_of(now, "song");
    let playing = now.get("playing").and_then(Value::as_bool).unwrap_or(false);
    if !song.is_empty() {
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
        items.push(Item {
            id: "now".into(),
            title: song.to_string(),
            subtitle,
            accessory: if position.is_empty() { String::new() } else { format!("{position} / {length}") },
            section: if playing { "Playing" } else { "Paused" }.into(),
            actions,
            detail,
            ..Item::default()
        });
    }
    let liked = now.get("liked").and_then(Value::as_bool).unwrap_or(false);
    let shuffle = now.get("shuffle").and_then(Value::as_bool).unwrap_or(false);
    let controls: [(&str, &str, &str, &str); 7] = [
        ("toggle", if playing { "Pause" } else { "Play" }, "play_pause", "play"),
        ("next", "Next Song", "next", "play"),
        ("previous", "Previous Song", "previous", "refresh"),
        ("like", if liked { "Remove from Liked Songs" } else { "Add to Liked Songs" }, if liked { "unlike" } else { "like" }, "star"),
        ("shuffle", if shuffle { "Turn Shuffle Off" } else { "Turn Shuffle On" }, if shuffle { "shuffle_off" } else { "shuffle_on" }, "swap"),
        ("louder", "Volume Up", "volume:10", "add"),
        ("quieter", "Volume Down", "volume:-10", "add"),
    ];
    let wanted = query.trim().to_lowercase();
    for (id, title, action, icon) in controls {
        if !wanted.is_empty() && !title.to_lowercase().contains(&wanted) {
            continue;
        }
        items.push(Item { id: id.into(), title: title.into(), section: "Controls".into(), actions: vec![callback(title, action.into(), icon)], ..Item::default() });
    }
    if !wanted.is_empty() {
        items.retain(|item| item.id != "now" || item.title.to_lowercase().contains(&wanted));
    }
    items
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
        call("now_playing", json!({})).map(|now| (player_items(&now, if command == "play" { "" } else { query }), "Nothing is playing"))
    };
    match said {
        Ok((mut items, empty)) => {
            if command == "play" && query.is_empty() {
                // Before anything's typed, what's playing, with a word on what to do.
                items.retain(|item| item.id == "now");
                items.insert(0, Item { id: "hint".into(), title: "Type a song, artist, album or playlist".into(), subtitle: "Enter plays it. Ctrl+K adds a song to the queue".into(), ..Item::default() });
            }
            Message::Items { id, items, empty: Some(empty.into()), filters: Vec::new() }
        }
        Err(message) => Message::Error { id, message },
    }
}

/// What a hidden preview shows: a saved answer from Spotlight, never asked for.
pub fn preview(command: &str, id: u64, query: &str, saved: &str) -> Message {
    let value: Value = serde_json::from_str(saved).unwrap_or(Value::Null);
    let items = if command == "play" && !query.trim().is_empty() { search_items(&value) } else { player_items(&value, query) };
    Message::Items { id, items, empty: Some("Nothing is playing".into()), filters: Vec::new() }
}

/// An item's callback: play, queue or a control. Playing closes the launcher; a control shows
/// what's playing again.
pub fn action(command: &str, action: &str, id: u64, query: &str, post: impl FnOnce(Message) + Send + 'static) {
    let (command, action, query) = (command.to_string(), action.to_string(), query.to_string());
    let _ = std::thread::Builder::new().name("orbit-spotlight".into()).spawn(move || {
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
    });
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let items = player_items(&now, "");
        assert_eq!(items[0].title, "Lie");
        assert!(items[0].detail.contains("Up next"));
        assert!(items[0].detail.contains("Remember This"));
        assert_eq!(items[1].title, "Pause", "playing, so the first control pauses");
        assert_eq!(player_items(&now, "next").iter().map(|item| item.title.as_str()).collect::<Vec<_>>(), ["Next Song"]);
    }

    /// Asks the Spotlight running on this PC what's playing and searches it, without playing
    /// anything. Run by hand: `cargo test -p orbit-windows real_spotlight -- --ignored --nocapture`.
    #[test]
    #[ignore = "asks the Spotlight on this PC"]
    fn real_spotlight_answers() {
        for (command, query) in [("player", ""), ("play", "nf")] {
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
