//! Draws the row of cards under the search box. What they are is in `crate::widgets`.
//!
//! Every card is laid out the same way, so a row of them reads as one thing: a picture on the
//! left, a line over a smaller line beside it, and, where the card is wide enough, more on the
//! right. A card at rest is a faint wash on the sheet. The one the keys are on takes the
//! selection's fill, and the one under the pointer a lighter one, as a row in the list does.

use super::*;
use crate::widgets::{Button, Note, Pointed};
use orbit_core::widgets::{WidgetKind, WidgetSlot};

/// How far under the search box the cards start, and how tall they are. With the gap below them
/// that's two rows' room. See [`super::WIDGETS_HEIGHT`].
const CARD_TOP_DIP: i32 = 2;
const CARD_DIP: i32 = 68;
const GAP_DIP: i32 = 8;
const PAD_DIP: i32 = 12;
/// The picture on a card's left: a cover, a symbol on a tile, the weather or the timer's ring.
const LEAD_DIP: i32 = 44;
const LEAD_RADIUS: i32 = 10;
const BUTTON_DIP: i32 = 28;
/// A card at rest, and with the pointer over it.
const ALPHA_CARD: u8 = 8;
const ALPHA_CARD_HOVER: u8 = 15;

/// Everything the cards show.
pub struct RowState<'a> {
    pub slots: &'a [WidgetSlot],
    /// The card the keys are on.
    pub focus: Option<usize>,
    pub pointed: Option<Pointed>,
    pub weather: &'a mut crate::weather::Weather,
    /// Whether the weather may be asked for at all.
    pub weather_on: bool,
    pub countdown: Option<&'a crate::clock::Countdown>,
    pub stopwatch: &'a crate::clock::Stopwatch,
    pub media: &'a crate::media::Media,
    pub notes: &'a [Note],
}

/// How large a cover is drawn, in pixels, so it can be read at that size.
pub fn art_size(dpi: u32) -> i32 {
    scale(LEAD_DIP, dpi)
}

/// One card while it's drawn: where it is and the colours of its words.
struct Card {
    area: RECT,
    index: usize,
    span: u8,
    /// The main line, the line under it, and what's fainter still.
    title: Rgb,
    soft: Rgb,
    faint: Rgb,
    /// The button the pointer is over, if it's over one of this card's.
    over: Option<Button>,
}

impl Card {
    fn middle(&self) -> i32 {
        (self.area.top + self.area.bottom) / 2
    }
}

/// Draws the row. Returns where each card is, and the buttons on them, for the pointer.
pub(super) fn draw(buffer: &mut Backbuffer, paint: &Paint, state: RowState, width: i32) -> (Vec<RECT>, Vec<(RECT, usize, Button)>) {
    let (theme, dpi, hc) = (paint.theme, paint.dpi, paint.hc);
    let left = scale(ROW_INSET, dpi);
    let top = scale(INPUT_HEIGHT + CARD_TOP_DIP, dpi);
    let height = scale(CARD_DIP, dpi);
    let radius = scale(ROW_RADIUS, dpi) as f32;
    let frames = orbit_core::widgets::frames(state.slots, width - 2 * left, scale(GAP_DIP, dpi));
    let mut cards = Vec::with_capacity(frames.len());
    let mut buttons = Vec::new();
    for (index, (slot, (x, w))) in state.slots.iter().zip(frames).enumerate() {
        let area = RECT { left: left + x, top, right: left + x + w, bottom: top + height };
        let focused = state.focus == Some(index);
        let hovered = !focused && state.pointed.is_some_and(|(at, _)| at == index);
        if focused {
            buffer.fill_round_rect_alpha(area.left, area.top, w, height, radius, paint.selection.0, paint.selection.1);
            if hc {
                // As on a row: marks the selection without relying on telling two colours apart.
                let bar = scale(14, dpi);
                buffer.fill_round_rect(area.left + scale(3, dpi), area.top + (height - bar) / 2, scale(3, dpi), bar, scale(2, dpi) as f32, theme.accent);
            }
        } else if hc {
            buffer.stroke_round_rect_alpha(area.left, area.top, w, height, radius, paint.thin as f32, theme.edge, 255);
            if hovered {
                draw_hover(buffer, paint, area, radius);
            }
        } else {
            buffer.fill_round_rect_alpha(area.left, area.top, w, height, radius, theme.overlay, if hovered { ALPHA_CARD_HOVER } else { ALPHA_CARD });
        }
        // Its words step forward with it, as a row's do.
        let lit = focused || (hovered && !hc);
        let card = Card {
            area,
            index,
            span: slot.span,
            title: if lit { theme.selection_text } else { paint.rest },
            soft: if focused && hc { theme.selection_text } else if lit { paint.lit_soft } else { theme.secondary },
            faint: if focused && hc { theme.selection_text } else { theme.tertiary },
            over: state.pointed.filter(|(at, _)| *at == index).and_then(|(_, button)| button),
        };
        match slot.kind {
            WidgetKind::Weather => draw_weather_card(buffer, paint, &card, state.weather, state.weather_on),
            WidgetKind::NowPlaying => draw_playing_card(buffer, paint, &card, state.media, &mut buttons),
            WidgetKind::Timer => draw_timer_card(buffer, paint, &card, state.countdown, state.stopwatch),
            WidgetKind::Notes => draw_notes_card(buffer, paint, &card, state.notes),
        }
        cards.push(area);
    }
    (cards, buttons)
}

/// Where a card's picture goes, and where its words start.
fn lead(card: &Card, dpi: u32) -> (RECT, i32) {
    let size = scale(LEAD_DIP, dpi);
    let left = card.area.left + scale(PAD_DIP, dpi);
    let top = card.middle() - size / 2;
    (RECT { left, top, right: left + size, bottom: top + size }, left + size + scale(10, dpi))
}

/// A symbol on a quiet tile, where a card has no picture of its own.
fn draw_lead_tile(buffer: &mut Backbuffer, paint: &Paint, card: &Card, at: RECT, glyph: char) {
    let size = at.right - at.left;
    if paint.hc {
        buffer.stroke_round_rect_alpha(at.left, at.top, size, size, scale(LEAD_RADIUS, paint.dpi) as f32, paint.thin as f32, card.soft, 255);
    } else {
        buffer.fill_round_rect_alpha(at.left, at.top, size, size, scale(LEAD_RADIUS, paint.dpi) as f32, paint.tile.0, paint.tile.1);
    }
    text::draw(buffer, &glyph.to_string(), &paint.fonts.icon_large, card.soft, at, Align::Center);
}

/// A line over a smaller one, together in the middle of the card's height. A line alone sits in
/// the middle by itself. `big` sets the first in the cards' large face, for a number.
fn draw_lines(buffer: &mut Backbuffer, paint: &Paint, card: &Card, left: i32, right: i32, title: &str, sub: &str, big: bool) {
    if right - left < scale(12, paint.dpi) {
        return;
    }
    let (fonts, dpi) = (paint.fonts, paint.dpi);
    // Geist's line boxes are tall, so a title over smaller text is set a little tighter.
    let (title_h, sub_h) = if big { (scale(27, dpi), scale(17, dpi)) } else { (scale(19, dpi), scale(18, dpi)) };
    let block = if sub.is_empty() { title_h } else { title_h + sub_h };
    let top = card.middle() - block / 2;
    let face = if big { &fonts.widget } else { &fonts.title };
    text::draw(buffer, title, face, card.title, RECT { left, top, right, bottom: top + title_h }, Align::Left);
    if !sub.is_empty() {
        text::draw(buffer, sub, &fonts.small, card.soft, RECT { left, top: top + title_h, right, bottom: top + title_h + sub_h }, Align::Left);
    }
}

fn draw_weather_card(buffer: &mut Backbuffer, paint: &Paint, card: &Card, weather: &mut crate::weather::Weather, on: bool) {
    use orbit_core::weather::{degrees, describe, emoji};
    let (fonts, dpi) = (paint.fonts, paint.dpi);
    let px = |dip: i32| scale(dip, dpi);
    let (at, text_x) = lead(card, dpi);
    let right = card.area.right - px(PAD_DIP);
    let Some(forecast) = weather.forecast.clone() else {
        // Fewer words on the narrowest card, which has room for a couple.
        let narrow = card.span <= 3;
        let why = if !on {
            if narrow { "Turned off" } else { "Turned off in Settings" }
        } else if weather.busy {
            "Looking it up\u{2026}"
        } else if weather.problem.is_some() {
            if narrow { "Not reached" } else { "Couldn\u{2019}t reach Open-Meteo" }
        } else if narrow {
            "No place yet"
        } else {
            "Enter to choose a place"
        };
        draw_lead_tile(buffer, paint, card, at, GLYPH_WEATHER);
        draw_lines(buffer, paint, card, text_x, right, "Weather", why, false);
        return;
    };
    let picture = px(34);
    weather_icon(buffer, &mut weather.icons, emoji(forecast.now.code, forecast.now.is_day), at.left + (at.right - at.left - picture) / 2, card.middle() - picture / 2, picture);

    // On the right, as the card gets wider: today's high and low, then the hours to come.
    let mut text_right = right;
    if card.span == 6 || card.span == 12 {
        if let Some(today) = forecast.days.first() {
            let block = px(104);
            let side = |top: i32, h: i32| RECT { left: text_right - block, top, right: text_right, bottom: top + h };
            let top = card.middle() - px(18);
            text::draw(buffer, &format!("H {}   L {}", degrees(today.high), degrees(today.low)), &fonts.title, card.title, side(top, px(19)), Align::Right);
            text::draw(buffer, &format!("Feels like {}", degrees(forecast.now.feels_like)), &fonts.small, card.soft, side(top + px(19), px(18)), Align::Right);
            text_right -= block + px(14);
        }
    }
    if card.span >= 8 {
        // Every third hour, as the weather's own page shows them.
        let shown = if card.span == 8 { 4 } else { 5 };
        let ahead: Vec<&orbit_core::weather::Hour> = forecast.hours.iter().skip(3).step_by(3).take(shown).collect();
        let column = px(46);
        let from = text_right - column * ahead.len() as i32;
        let small = px(18);
        for (place, hour) in ahead.iter().enumerate() {
            let x = from + column * place as i32;
            let line = |top: i32, h: i32| RECT { left: x, top, right: x + column, bottom: top + h };
            let top = card.area.top + px(9);
            text::draw(buffer, &hour.label, &fonts.hint, card.faint, line(top, px(15)), Align::Center);
            weather_icon(buffer, &mut weather.icons, emoji(hour.code, hour.is_day), x + (column - small) / 2, top + px(16), small);
            text::draw(buffer, &degrees(hour.temperature), &fonts.hint, card.title, line(top + px(35), px(15)), Align::Center);
        }
        if !ahead.is_empty() {
            text_right = from - px(10);
        }
    }

    let place = weather.place.as_ref().map(|place| place.name.clone()).unwrap_or_default();
    let words = describe(forecast.now.code);
    // The narrowest card has room to say where, or what it's like, but not both.
    let under = if place.is_empty() {
        words.to_string()
    } else if card.span <= 3 {
        place
    } else {
        format!("{place} \u{00B7} {words}")
    };
    draw_lines(buffer, paint, card, text_x, text_right, &degrees(forecast.now.temperature), &under, true);
}

/// A round button on a card: lit under the pointer, and otherwise only its symbol.
fn draw_button(buffer: &mut Backbuffer, paint: &Paint, card: &Card, right: i32, glyph: char, button: Button, buttons: &mut Vec<(RECT, usize, Button)>) -> i32 {
    let size = scale(BUTTON_DIP, paint.dpi);
    let top = card.middle() - size / 2;
    let area = RECT { left: right - size, top, right, bottom: top + size };
    let over = card.over == Some(button);
    if over {
        if paint.hc {
            draw_hover(buffer, paint, area, size as f32 / 2.0);
        } else {
            buffer.fill_round_rect_alpha(area.left, area.top, size, size, size as f32 / 2.0, paint.selection.0, paint.selection.1);
        }
    }
    let ink = if over && !paint.hc { paint.theme.selection_text } else { card.soft };
    text::draw(buffer, &glyph.to_string(), &paint.fonts.icon_tile, ink, area, Align::Center);
    buttons.push((area, card.index, button));
    area.left
}

fn draw_playing_card(buffer: &mut Backbuffer, paint: &Paint, card: &Card, media: &crate::media::Media, buttons: &mut Vec<(RECT, usize, Button)>) {
    let dpi = paint.dpi;
    let px = |dip: i32| scale(dip, dpi);
    let (at, text_x) = lead(card, dpi);
    let mut right = card.area.right - px(PAD_DIP);
    let Some(playing) = &media.now else {
        draw_lead_tile(buffer, paint, card, at, GLYPH_MUSIC);
        draw_lines(buffer, paint, card, text_x, right, if card.span <= 3 { "Not playing" } else { "Nothing playing" }, "", false);
        return;
    };
    let size = at.right - at.left;
    match media.cover().filter(|art| art.size == size) {
        Some(art) => buffer.blit_premultiplied_rect(at.left, at.top, size, size, px(LEAD_RADIUS) as f32, &art.pixels),
        None => draw_lead_tile(buffer, paint, card, at, GLYPH_MUSIC),
    }
    // Play and pause from a third of the row up, and the tracks either side from half of it.
    if card.span >= 4 {
        let gap = px(2);
        let edge = right + px(4);
        let mut x = edge;
        if card.span >= 6 && playing.can_next {
            x = draw_button(buffer, paint, card, x, GLYPH_NEXT, Button::Next, buttons) - gap;
        }
        x = draw_button(buffer, paint, card, x, if playing.playing { GLYPH_PAUSE } else { GLYPH_PLAY }, Button::PlayPause, buttons) - gap;
        if card.span >= 6 && playing.can_previous {
            x = draw_button(buffer, paint, card, x, GLYPH_PREVIOUS, Button::Previous, buttons) - gap;
        }
        right = x - px(6);
    }
    // The singer, and on a wide card where it's playing too.
    let under = match (playing.artist.is_empty(), playing.app.is_empty()) {
        (true, _) => playing.app.clone(),
        (false, false) if card.span >= 8 => format!("{} \u{00B7} {}", playing.artist, playing.app),
        _ => playing.artist.clone(),
    };
    draw_lines(buffer, paint, card, text_x, right, &playing.title, &under, false);
}

/// What the Timer card says: the time, the line under it, how far round its ring is, whether
/// anything is running at all, and what a wide card adds on the right.
pub struct TimerFace {
    pub time: String,
    pub under: &'static str,
    /// How much of the ring is filled, from twelve o'clock, and whether it empties (a timer) or
    /// fills (a stopwatch).
    pub filled: f32,
    pub empties: bool,
    pub idle: bool,
    pub beside: String,
}

/// The timer if there's one, else the stopwatch if it has been started, else nothing running.
pub fn timer_face(countdown: Option<&crate::clock::Countdown>, watch: &crate::clock::Stopwatch) -> TimerFace {
    use orbit_core::timer::{clock, describe};
    if let Some(timer) = countdown {
        let under = if timer.done { "Done" } else if timer.running() { "Timer" } else { "Paused" };
        return TimerFace { time: clock(timer.shown_seconds()), under, filled: timer.fraction_left(), empties: true, idle: timer.done, beside: format!("of {}", describe(timer.length)) };
    }
    if !watch.is_reset() {
        let elapsed = watch.elapsed();
        let under = if watch.running() { "Stopwatch" } else { "Paused" };
        return TimerFace { time: clock(elapsed.as_secs()), under, filled: (elapsed.as_secs_f32() % 60.0) / 60.0, empties: false, idle: false, beside: String::new() };
    }
    TimerFace { time: String::new(), under: "", filled: 0.0, empties: true, idle: true, beside: String::new() }
}

fn draw_timer_card(buffer: &mut Backbuffer, paint: &Paint, card: &Card, countdown: Option<&crate::clock::Countdown>, watch: &crate::clock::Stopwatch) {
    let (theme, fonts, dpi) = (paint.theme, paint.fonts, paint.dpi);
    let px = |dip: i32| scale(dip, dpi);
    let (at, text_x) = lead(card, dpi);
    let right = card.area.right - px(PAD_DIP);
    let face = timer_face(countdown, watch);

    // The ring: its track, and over it how much is left, or how far round this minute it is.
    let centre = ((at.left + at.right) as f32 / 2.0, (at.top + at.bottom) as f32 / 2.0);
    let (radius, thick) = (px(15) as f32, px(7) as f32 / 2.0);
    let track = if paint.hc { 255 } else if paint.dark { 30 } else { 26 };
    draw_arc(buffer, centre, radius, thick, 0.0, 1.0, (card.soft, card.soft), track);
    if !face.idle && face.filled > 0.0 {
        let colours = tile_colors(GLYPH_TIMER);
        let (from, sweep) = if face.empties { (1.0 - face.filled, face.filled) } else { (0.0, face.filled) };
        let ink = if paint.hc { (theme.accent, theme.accent) } else { colours };
        draw_arc(buffer, centre, radius, thick, from, sweep, ink, 255);
    }

    if face.time.is_empty() {
        draw_lines(buffer, paint, card, text_x, right, "No timer", if card.span <= 3 { "" } else { "Enter to set one" }, false);
        return;
    }
    let mut text_right = right;
    if card.span >= 6 && !face.beside.is_empty() {
        let width = text::width(&face.beside, &fonts.small) + px(2);
        text::draw(buffer, &face.beside, &fonts.small, card.soft, RECT { left: right - width, top: card.area.top, right, bottom: card.area.bottom }, Align::Right);
        text_right = right - width - px(10);
    }
    // Set from the left as any words are, so its digits sit as close as the face means them to.
    // Only what's after a digit that changed moves, and nothing is to the right of it to notice.
    let (time_h, under_h) = (px(27), px(17));
    let top = card.middle() - (time_h + under_h) / 2;
    let ink = if face.idle { card.soft } else { card.title };
    text::draw(buffer, &face.time, &fonts.widget, ink, RECT { left: text_x, top, right: text_right, bottom: top + time_h }, Align::Left);
    text::draw(buffer, face.under, &fonts.small, card.soft, RECT { left: text_x, top: top + time_h, right: text_right, bottom: top + time_h + under_h }, Align::Left);
}

/// How many notes a card this wide shows side by side.
pub fn notes_shown(span: u8) -> usize {
    match span {
        0..=4 => 1,
        5..=8 => 2,
        _ => 3,
    }
}

fn draw_notes_card(buffer: &mut Backbuffer, paint: &Paint, card: &Card, notes: &[Note]) {
    let dpi = paint.dpi;
    let px = |dip: i32| scale(dip, dpi);
    let (at, text_x) = lead(card, dpi);
    let right = card.area.right - px(PAD_DIP);
    draw_lead_tile(buffer, paint, card, at, GLYPH_NOTE);
    if notes.is_empty() {
        draw_lines(buffer, paint, card, text_x, right, "No notes yet", if card.span <= 3 { "" } else { "Enter to write one" }, false);
        return;
    }
    let shown = notes_shown(card.span).min(notes.len());
    let gap = px(22);
    let column = (right - text_x - gap * (shown as i32 - 1)) / shown as i32;
    for (place, note) in notes.iter().take(shown).enumerate() {
        let left = text_x + (column + gap) * place as i32;
        if place > 0 {
            // A hair between one note and the next.
            let line = px(26);
            buffer.fill_rect_alpha(left - gap / 2, card.middle() - line / 2, paint.thin, line, paint.divider.0, paint.divider.1);
        }
        let title = if note.title.trim().is_empty() { "Untitled" } else { note.title.as_str() };
        draw_lines(buffer, paint, card, left, left + column, title, note.preview.trim(), false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::{Countdown, Stopwatch};

    #[test]
    fn the_timer_card_says_what_is_running() {
        let idle = timer_face(None, &Stopwatch::default());
        assert!(idle.idle && idle.time.is_empty());

        let running = Countdown::with_left(300, 192);
        let face = timer_face(Some(&running), &Stopwatch::default());
        assert_eq!((face.time.as_str(), face.under, face.idle, face.empties), ("3:12", "Timer", false, true));
        assert_eq!(face.beside, "of 5 minutes");
        assert!((face.filled - 0.64).abs() < 0.01);

        let mut paused = Countdown::with_left(1500, 1100);
        paused.pause();
        assert_eq!(timer_face(Some(&paused), &Stopwatch::default()).under, "Paused");

        // A stopwatch shows when there's no timer, and the timer comes first when there's both.
        let mut watch = Stopwatch::from_elapsed(83);
        let face = timer_face(None, &watch);
        assert_eq!((face.time.as_str(), face.under, face.empties), ("1:23", "Stopwatch", false));
        assert_eq!(timer_face(Some(&running), &watch).under, "Timer");
        watch.pause();
        assert_eq!(timer_face(None, &watch).under, "Paused");
    }

    #[test]
    fn a_wider_notes_card_shows_more_notes() {
        assert_eq!([3, 4, 6, 8, 9, 12].map(notes_shown), [1, 1, 2, 2, 3, 3]);
    }
}
