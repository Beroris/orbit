//! The row of small cards under the launcher's search box: which ones are on it, in what order,
//! and how wide each is. Drawing them, and what each shows, belongs to the platform.
//!
//! The row is twelve units wide and holds up to four cards. A card is a quarter, a third, a half,
//! two thirds, three quarters or the whole of it, and the cards on a row always fill it.

use serde::{Deserialize, Serialize};

/// How many units the row is split into.
pub const UNITS: u8 = 12;
/// The most cards on the row.
pub const MOST: usize = 4;
/// The widths a card can have, in units.
pub const SPANS: [u8; 6] = [3, 4, 6, 8, 9, 12];

/// What a card shows.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum WidgetKind {
    Weather,
    NowPlaying,
    Timer,
    Notes,
}

impl WidgetKind {
    pub const ALL: [WidgetKind; 4] = [WidgetKind::Weather, WidgetKind::NowPlaying, WidgetKind::Timer, WidgetKind::Notes];

    pub const fn title(self) -> &'static str {
        match self {
            WidgetKind::Weather => "Weather",
            WidgetKind::NowPlaying => "Now Playing",
            WidgetKind::Timer => "Timer",
            WidgetKind::Notes => "Notes",
        }
    }

    /// One line on what it shows, for the list they're chosen from.
    pub const fn about(self) -> &'static str {
        match self {
            WidgetKind::Weather => "The weather now, where you last looked it up",
            WidgetKind::NowPlaying => "What's playing, with play and pause",
            WidgetKind::Timer => "The running timer or stopwatch",
            WidgetKind::Notes => "Your latest notes",
        }
    }
}

/// One card on the row.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct WidgetSlot {
    pub kind: WidgetKind,
    /// How wide it is, in the row's units.
    pub span: u8,
}

/// Reads the saved row. A card this version doesn't know, such as one added later, is left out
/// rather than making the whole file unreadable, and what's left is made to fill the row.
pub fn read_row<'de, D>(deserializer: D) -> Result<Vec<WidgetSlot>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let saved = Vec::<serde_json::Value>::deserialize(deserializer).unwrap_or_default();
    let mut row: Vec<WidgetSlot> = saved.into_iter().filter_map(|slot| serde_json::from_value(slot).ok()).collect();
    tidy(&mut row);
    Ok(row)
}

/// The widths of `count` cards that share the row equally.
fn equal(count: usize) -> u8 {
    UNITS / count.clamp(1, MOST) as u8
}

/// Every way `count` cards can fill the row.
fn layouts(count: usize) -> Vec<Vec<u8>> {
    fn fill(count: usize, left: u8, so_far: &mut Vec<u8>, out: &mut Vec<Vec<u8>>) {
        if count == 0 {
            if left == 0 {
                out.push(so_far.clone());
            }
            return;
        }
        for span in SPANS.into_iter().filter(|span| *span <= left) {
            so_far.push(span);
            fill(count - 1, left - span, so_far, out);
            so_far.pop();
        }
    }
    let mut out = Vec::new();
    fill(count, UNITS, &mut Vec::new(), &mut out);
    out
}

/// Whether these cards fill the row with widths a card can have.
fn fills(row: &[WidgetSlot]) -> bool {
    row.iter().all(|slot| SPANS.contains(&slot.span)) && row.iter().map(|slot| u32::from(slot.span)).sum::<u32>() == u32::from(UNITS)
}

/// Makes a row that was read from a file one that can be shown: each card once, four at most,
/// and widths that fill the row.
pub fn tidy(row: &mut Vec<WidgetSlot>) {
    let mut seen = Vec::new();
    row.retain(|slot| {
        let new = !seen.contains(&slot.kind);
        seen.push(slot.kind);
        new
    });
    row.truncate(MOST);
    if !row.is_empty() && !fills(row) {
        share_equally(row);
    }
}

fn share_equally(row: &mut [WidgetSlot]) {
    let span = equal(row.len());
    row.iter_mut().for_each(|slot| slot.span = span);
}

/// Whether the row has this card.
pub fn has(row: &[WidgetSlot], kind: WidgetKind) -> bool {
    row.iter().any(|slot| slot.kind == kind)
}

/// Puts a card at the end of the row, and every card shares the row equally again. False if it's
/// already there or the row is full.
pub fn add(row: &mut Vec<WidgetSlot>, kind: WidgetKind) -> bool {
    if has(row, kind) || row.len() >= MOST {
        return false;
    }
    row.push(WidgetSlot { kind, span: 0 });
    share_equally(row);
    true
}

/// Takes a card off the row, and the rest share it equally. False if it wasn't there.
pub fn remove(row: &mut Vec<WidgetSlot>, kind: WidgetKind) -> bool {
    let Some(at) = row.iter().position(|slot| slot.kind == kind) else { return false };
    row.remove(at);
    share_equally(row);
    true
}

/// Moves the card at `at` one place left or right, keeping its width. Where it is afterwards, or
/// None if it's already at that end.
pub fn shift(row: &mut [WidgetSlot], at: usize, by: i32) -> Option<usize> {
    let to = at.checked_add_signed(by.signum() as isize).filter(|to| *to < row.len())?;
    if at >= row.len() || to == at {
        return None;
    }
    row.swap(at, to);
    Some(to)
}

/// Makes the card at `at` one step wider or narrower. The others give or take the room, the
/// nearest ones first, and as little as will do. False if it can't go further that way.
pub fn resize(row: &mut [WidgetSlot], at: usize, wider: bool) -> bool {
    let Some(now) = row.get(at).map(|slot| slot.span) else { return false };
    let before: Vec<u8> = row.iter().map(|slot| slot.span).collect();
    let change = |layout: &Vec<u8>| -> (u8, u32, u32) {
        let step = layout[at].abs_diff(now);
        let moved: u32 = layout.iter().zip(&before).map(|(to, from)| u32::from(to.abs_diff(*from))).sum();
        let far: u32 = layout.iter().zip(&before).enumerate().map(|(index, (to, from))| u32::from(to.abs_diff(*from)) * index.abs_diff(at) as u32).sum();
        (step, moved, far)
    };
    let best = layouts(row.len()).into_iter().filter(|layout| if wider { layout[at] > now } else { layout[at] < now }).min_by_key(change);
    let Some(best) = best else { return false };
    row.iter_mut().zip(best).for_each(|(slot, span)| slot.span = span);
    true
}

/// Where each card sits in a row `width` pixels wide with `gap` between cards: its left edge and
/// its width. The last card ends exactly at `width`.
pub fn frames(row: &[WidgetSlot], width: i32, gap: i32) -> Vec<(i32, i32)> {
    let mut out = Vec::with_capacity(row.len());
    let mut units = 0i32;
    for (index, slot) in row.iter().enumerate() {
        let edge = |units: i32| (width + gap) * units / i32::from(UNITS);
        let left = edge(units);
        units += i32::from(slot.span);
        let right = if index + 1 == row.len() { width } else { edge(units) - gap };
        out.push((left, (right - left).max(0)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(kinds: &[WidgetKind]) -> Vec<WidgetSlot> {
        let mut row = Vec::new();
        for kind in kinds {
            assert!(add(&mut row, *kind));
        }
        row
    }

    fn spans(row: &[WidgetSlot]) -> Vec<u8> {
        row.iter().map(|slot| slot.span).collect()
    }

    use WidgetKind::{Notes, NowPlaying, Timer, Weather};

    #[test]
    fn cards_share_the_row_equally_as_they_come_and_go() {
        let mut cards = Vec::new();
        for (kind, expected) in [(Weather, vec![12]), (Timer, vec![6, 6]), (Notes, vec![4, 4, 4]), (NowPlaying, vec![3, 3, 3, 3])] {
            assert!(add(&mut cards, kind));
            assert_eq!(spans(&cards), expected);
        }
        assert!(remove(&mut cards, Timer));
        assert_eq!(spans(&cards), vec![4, 4, 4]);
        assert!(!remove(&mut cards, Timer));
    }

    #[test]
    fn a_card_is_on_the_row_once_and_the_row_holds_four() {
        let mut cards = row(&[Weather]);
        assert!(!add(&mut cards, Weather));
        let mut full = row(&WidgetKind::ALL);
        assert_eq!(full.len(), MOST);
        assert!(!add(&mut full, Notes));
        assert_eq!(spans(&full), vec![3, 3, 3, 3]);
    }

    #[test]
    fn every_layout_fills_the_row() {
        assert_eq!(layouts(1), vec![vec![12]]);
        assert_eq!(layouts(2).len(), 5);
        assert_eq!(layouts(3).len(), 4);
        assert_eq!(layouts(4), vec![vec![3, 3, 3, 3]]);
        for count in 1..=MOST {
            for layout in layouts(count) {
                assert_eq!(layout.iter().map(|span| u32::from(*span)).sum::<u32>(), 12);
            }
        }
    }

    #[test]
    fn a_card_grows_and_shrinks_a_step_at_a_time() {
        let mut two = row(&[Weather, Timer]);
        assert!(resize(&mut two, 0, true));
        assert_eq!(spans(&two), vec![8, 4]);
        assert!(resize(&mut two, 0, true));
        assert_eq!(spans(&two), vec![9, 3]);
        assert!(!resize(&mut two, 0, true));
        assert!(resize(&mut two, 0, false));
        assert_eq!(spans(&two), vec![8, 4]);
        // Growing the second one takes the room from the first.
        assert!(resize(&mut two, 1, true));
        assert_eq!(spans(&two), vec![6, 6]);
    }

    #[test]
    fn the_nearest_card_gives_or_takes_the_room() {
        let mut three = row(&[Weather, Timer, Notes]);
        assert!(resize(&mut three, 0, false));
        assert_eq!(spans(&three), vec![3, 6, 3]);
        let mut three = row(&[Weather, Timer, Notes]);
        assert!(resize(&mut three, 2, true));
        assert_eq!(spans(&three), vec![3, 3, 6]);
        assert!(!resize(&mut three, 2, true));
        // One card, or four, has only one width.
        let mut one = row(&[Weather]);
        assert!(!resize(&mut one, 0, true) && !resize(&mut one, 0, false));
        let mut four = row(&WidgetKind::ALL);
        assert!(!resize(&mut four, 1, true) && !resize(&mut four, 1, false));
        assert!(!resize(&mut four, 9, true));
    }

    #[test]
    fn a_card_moves_along_the_row_with_its_width() {
        let mut two = row(&[Weather, Timer]);
        assert!(resize(&mut two, 0, true));
        assert_eq!(shift(&mut two, 0, 1), Some(1));
        assert_eq!(two[1], WidgetSlot { kind: Weather, span: 8 });
        assert_eq!(two[0], WidgetSlot { kind: Timer, span: 4 });
        assert_eq!(shift(&mut two, 1, 1), None);
        assert_eq!(shift(&mut two, 0, -1), None);
        assert_eq!(shift(&mut two, 5, -1), None);
    }

    #[test]
    fn a_saved_row_that_makes_no_sense_is_put_right() {
        let mut odd = vec![WidgetSlot { kind: Weather, span: 5 }, WidgetSlot { kind: Weather, span: 3 }, WidgetSlot { kind: Notes, span: 20 }];
        tidy(&mut odd);
        assert_eq!(odd, vec![WidgetSlot { kind: Weather, span: 6 }, WidgetSlot { kind: Notes, span: 6 }]);
        let mut fine = vec![WidgetSlot { kind: Timer, span: 9 }, WidgetSlot { kind: Notes, span: 3 }];
        tidy(&mut fine);
        assert_eq!(spans(&fine), vec![9, 3]);
        let mut none = Vec::new();
        tidy(&mut none);
        assert!(none.is_empty());
    }

    #[test]
    fn a_card_from_a_later_version_is_left_out() {
        #[derive(Deserialize)]
        struct Holder {
            #[serde(deserialize_with = "read_row")]
            row: Vec<WidgetSlot>,
        }
        let json = r#"{"row":[{"kind":"weather","span":4},{"kind":"stocks","span":4},{"kind":"notes","span":4}]}"#;
        let holder: Holder = serde_json::from_str(json).unwrap();
        assert_eq!(holder.row, vec![WidgetSlot { kind: Weather, span: 6 }, WidgetSlot { kind: Notes, span: 6 }]);
        let holder: Holder = serde_json::from_str(r#"{"row":"nonsense"}"#).unwrap();
        assert!(holder.row.is_empty());
    }

    #[test]
    fn cards_fill_the_width_with_even_gaps() {
        let cards = row(&[Weather, Timer, Notes]);
        let placed = frames(&cards, 700, 8);
        assert_eq!(placed.len(), 3);
        assert_eq!(placed[0].0, 0);
        assert_eq!(placed[2].0 + placed[2].1, 700);
        for pair in placed.windows(2) {
            assert_eq!(pair[1].0 - (pair[0].0 + pair[0].1), 8);
        }
        let mut two = row(&[Weather, Timer]);
        resize(&mut two, 0, true);
        let placed = frames(&two, 700, 8);
        // Two thirds of the row lines up with two of three equal cards.
        assert_eq!(placed[1].0, frames(&cards, 700, 8)[2].0);
        assert_eq!(frames(&row(&[Weather]), 700, 8), vec![(0, 700)]);
    }
}
