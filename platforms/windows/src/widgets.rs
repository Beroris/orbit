//! The row of small cards under the launcher's search box, on the home search while nothing is
//! typed: the weather, what's playing, the timer and the latest notes. Which cards there are and
//! how wide each is comes from `orbit_core::widgets` and the settings. This is what the row holds
//! while the launcher is open. Its drawing is in `ui/widget_row.rs`, and its keys, clicks and
//! menus in `app/widget_row.rs`.

use crate::rows::{GLYPH_MUSIC, GLYPH_NOTE, GLYPH_TIMER, GLYPH_WEATHER};
use orbit_core::widgets::WidgetKind;
use windows::Win32::Foundation::RECT;

/// What the menu that chooses the cards is called.
pub const MENU_TITLE: &str = "Widgets";
/// How many notes the Notes card keeps: what its widest size shows, and what its menu lists.
pub const NOTES_KEPT: usize = 5;

/// A note on the Notes card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub id: i64,
    pub title: String,
    pub preview: String,
}

/// Something a card, or its menu, can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// What Enter does on the card.
    Open(WidgetKind),
    Add(WidgetKind),
    Remove(WidgetKind),
    /// One place left or right along the row.
    Move(WidgetKind, i32),
    /// A step wider, or narrower.
    Resize(WidgetKind, bool),
    Media(crate::media::Command),
    /// The Spotlight extension's search, to find something to play.
    FindMusic,
}

/// A part of a card that takes a click of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Previous,
    PlayPause,
    Next,
}

/// What the pointer is over: a card, and the button on it if it's over one.
pub type Pointed = (usize, Option<Button>);

#[derive(Default)]
pub struct Widgets {
    /// The card the keys are on, while they're on the row rather than the list.
    pub focus: Option<usize>,
    /// The card they were last on, so going back up to the row returns to it.
    pub last_focus: usize,
    /// Where each card was last drawn.
    pub cards: Vec<RECT>,
    /// The buttons on them, and whose each is.
    pub buttons: Vec<(RECT, usize, Button)>,
    /// What the pointer was over when the row was last drawn.
    pub pointed: Option<Pointed>,
    /// For a preview: the card drawn as if the pointer were over it.
    pub preview_pointed: Option<Pointed>,
    pub notes: Vec<Note>,
    pub media: crate::media::Media,
    /// Whether the row was showing when the list was last made, so what it shows is asked for
    /// once each time it comes into view.
    pub was_shown: bool,
    /// A press on a card's button did its work as it went down, so its release does nothing.
    pub press_taken: bool,
}

impl Widgets {
    /// Which card, and which button on it, is at a point in the launcher.
    pub fn at(&self, x: i32, y: i32) -> Option<Pointed> {
        let inside = |area: &RECT| x >= area.left && x < area.right && y >= area.top && y < area.bottom;
        let card = self.cards.iter().position(inside)?;
        let button = self.buttons.iter().find(|(area, of, _)| *of == card && inside(area)).map(|(_, _, button)| *button);
        Some((card, button))
    }

    /// The launcher closed: the keys leave the row, and nothing it drew is kept.
    pub fn put_away(&mut self) {
        self.focus = None;
        self.cards.clear();
        self.buttons.clear();
        self.pointed = None;
        self.was_shown = false;
        self.press_taken = false;
        self.media.stop();
    }
}

/// Whether Enter on the Now Playing card opens the Spotlight extension's search: when it's on and
/// nothing is playing. With music playing, Enter plays and pauses. `app` is the app Windows names
/// as playing, if anything is.
pub fn finds_music(extension_on: bool, app: Option<&str>) -> bool {
    extension_on && app.is_none()
}

/// Whether the music Windows names is Spotlight's, so its own controls are worth offering.
pub fn is_spotlights(app: &str) -> bool {
    app.eq_ignore_ascii_case(orbit_core::builtin_ext::BuiltinExt::Spotlight.name())
}

/// The symbol that stands for a card in menus.
pub const fn glyph(kind: WidgetKind) -> char {
    match kind {
        WidgetKind::Weather => GLYPH_WEATHER,
        WidgetKind::NowPlaying => GLYPH_MUSIC,
        WidgetKind::Timer => GLYPH_TIMER,
        WidgetKind::Notes => GLYPH_NOTE,
    }
}

/// A made-up forecast, for drawing the Weather card in a preview.
pub fn sample_forecast() -> orbit_core::weather::Forecast {
    use orbit_core::weather::{Day, Forecast, Hour, Now};
    // A day from two in the afternoon: a little warmer, then rain in the evening and a clear night.
    let hours = (0..24u32).map(|ahead| {
        let hour = (14 + ahead) % 24;
        let label = if ahead == 0 { "Now".to_string() } else { format!("{hour:02}") };
        let temperature = 12.0 + 2.0 * (1.0 - (ahead as f64 - 2.0).abs() / 6.0).max(-1.5);
        let code = match ahead { 0..=4 => 3, 5..=8 => 61, _ => 1 };
        Hour { label, temperature: temperature.round(), code, is_day: (7..20).contains(&hour) }
    });
    Forecast {
        now: Now { temperature: 12.0, feels_like: 10.0, humidity: 71.0, wind: 14.0, code: 3, is_day: true },
        hours: hours.collect(),
        days: vec![Day { label: "Today".into(), high: 14.0, low: 8.0, code: 3, rain: Some(40) }],
        fahrenheit: false,
    }
}

/// A made-up cover, for drawing the Now Playing card in a preview: a plain square with a disc.
pub fn sample_art(size: i32) -> crate::media::Art {
    let mut pixels = vec![0u8; (size * size * 4) as usize];
    let middle = (size as f32 - 1.0) / 2.0;
    for y in 0..size {
        for x in 0..size {
            let far = ((x as f32 - middle).powi(2) + (y as f32 - middle).powi(2)).sqrt() / size as f32;
            let (b, g, r) = if far < 0.09 { (236, 232, 228) } else if far < 0.33 { (92, 61, 38) } else { (148, 104, 64) };
            let at = ((y * size + x) * 4) as usize;
            pixels[at..at + 4].copy_from_slice(&[b, g, r, 255]);
        }
    }
    crate::media::Art { size, pixels }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_on_now_playing_finds_music_only_when_none_is_playing() {
        // Off: nothing changes, whatever is playing.
        assert!(!finds_music(false, Some("Spotlight")));
        assert!(!finds_music(false, None));
        // On: silence opens its search, and music is left to play and pause.
        assert!(finds_music(true, None));
        assert!(!finds_music(true, Some("Spotlight")));
        assert!(!finds_music(true, Some("Chrome")));
        // What Windows calls Spotlight reads as its name.
        assert!(is_spotlights(&crate::media::app_name("Spotlight.exe")));
        assert!(!is_spotlights("Chrome"));
    }

    #[test]
    fn a_point_is_on_a_card_and_perhaps_on_its_button() {
        let card = |left: i32| RECT { left, top: 60, right: left + 100, bottom: 130 };
        let widgets = Widgets {
            cards: vec![card(10), card(118)],
            buttons: vec![(RECT { left: 180, top: 80, right: 208, bottom: 108 }, 1, Button::PlayPause)],
            ..Widgets::default()
        };
        assert_eq!(widgets.at(20, 70), Some((0, None)));
        assert_eq!(widgets.at(130, 70), Some((1, None)));
        assert_eq!(widgets.at(190, 90), Some((1, Some(Button::PlayPause))));
        // The gap between two cards, and the list below them, are neither.
        assert_eq!(widgets.at(112, 70), None);
        assert_eq!(widgets.at(20, 140), None);
    }
}
