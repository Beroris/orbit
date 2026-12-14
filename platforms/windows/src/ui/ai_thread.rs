//! Draws the AI thread: one conversation under the search box, in place of a list. What's in it
//! is `crate::ai`'s, and what the keys and the wheel do to it is in `crate::app::ai_thread`.
//!
//! A question sits on the right in a quiet fill, as wide as its words. Its answer is plain text
//! on the left, under it, with nothing around it: the answer is what's read, so it gets the room.
//! A new question goes to the top of the view and its answer is written downwards from there, so
//! nothing being read moves while more of it arrives.

use super::*;
use crate::ai::{State, Thread};
use std::cell::RefCell;
use std::collections::HashMap;

/// How far in from the launcher's sides the thread keeps.
const SIDE_DIP: i32 = 22;
/// Above the first question, and under the last answer.
const TOP_DIP: i32 = 10;
const BOTTOM_DIP: i32 = 16;
const BUBBLE_PAD_X: i32 = 12;
const BUBBLE_PAD_Y: i32 = 8;
const BUBBLE_RADIUS: i32 = 12;
/// A question takes at most this share of the width, and an answer stops this short of the right.
const QUESTION_SHARE: (i32, i32) = (3, 4);
const ANSWER_SHORT_DIP: i32 = 36;
const AFTER_QUESTION_DIP: i32 = 12;
const AFTER_TURN_DIP: i32 = 24;
/// Over how far the thread fades out where it runs under the search box or into the footer.
const FADE_DIP: i32 = 18;

/// Where the thread was drawn, for the keys and the wheel to move it from.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Drawn {
    /// How far down it's scrolled, in pixels.
    pub at: i32,
    /// The furthest it scrolls.
    pub most: i32,
    /// How tall the room it's shown in is.
    pub page: i32,
}

/// A piece of text as it's laid out: the text, the width it wraps at, and the face, which is a
/// new one whenever the size of the text changes.
type Laid = (u64, i32, u32);

/// How many laid-out pieces are kept. A view holds a handful, and an answer on its way leaves one
/// behind for every frame of it.
const BLOCKS_KEPT: usize = 24;

thread_local! {
    /// How big each piece of text comes out, so that only the answer being written is laid out
    /// again from one frame to the next.
    static SIZES: RefCell<HashMap<Laid, (i32, i32)>> = RefCell::new(HashMap::new());
    /// The pieces in view, laid out, so that scrolling draws them without laying them out again.
    static BLOCKS: RefCell<HashMap<Laid, text::Block>> = RefCell::new(HashMap::new());
    /// The answer being written, as it was last laid out. It's let go of when more has arrived.
    static WRITING: std::cell::Cell<Option<Laid>> = const { std::cell::Cell::new(None) };
}

/// Runs `with` on `text` laid out, from the last frame's if it was there.
fn with_block<T>(text: &str, face: &text::Face, width: i32, with: impl FnOnce(&text::Block) -> T) -> Option<T> {
    let key = (motion::key(text), width, face.id());
    BLOCKS.with_borrow_mut(|blocks| {
        if !blocks.contains_key(&key) {
            let block = text::block(text, face, width)?;
            if blocks.len() >= BLOCKS_KEPT {
                blocks.clear();
            }
            blocks.insert(key, block);
        }
        blocks.get(&key).map(with)
    })
}

/// How big `text` comes out. `writing` is for an answer still on its way: its size isn't kept,
/// since it's another text by the next time, and neither is how it was laid out before.
fn size(text: &str, face: &text::Face, width: i32, writing: bool) -> (i32, i32) {
    let key = (motion::key(text), width, face.id());
    if writing {
        if let Some(before) = WRITING.replace(Some(key)).filter(|before| *before != key) {
            BLOCKS.with_borrow_mut(|blocks| blocks.remove(&before));
        }
        return with_block(text, face, width, |block| (block.width, block.height)).unwrap_or((0, 0));
    }
    if let Some(size) = SIZES.with_borrow(|sizes| sizes.get(&key).copied()) {
        return size;
    }
    let size = with_block(text, face, width, |block| (block.width, block.height)).unwrap_or((0, 0));
    SIZES.with_borrow_mut(|sizes| {
        if sizes.len() > 600 {
            sizes.clear();
        }
        sizes.insert(key, size);
    });
    size
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Question,
    Answer,
    /// Something Orbit says about a turn, not the model: that it's thinking, or what went wrong.
    Note,
}

struct Piece<'a> {
    kind: Kind,
    text: &'a str,
    /// From the top of the thread, not of the view.
    top: i32,
    width: i32,
    height: i32,
}

/// The room the thread is shown in.
fn room(width: i32, height: i32, dpi: u32) -> RECT {
    RECT { left: scale(SIDE_DIP, dpi), top: scale(INPUT_HEIGHT, dpi), right: width - scale(SIDE_DIP, dpi), bottom: height - scale(FOOTER_HEIGHT, dpi) }
}

/// Draws the thread scrolled to `wanted`, or, with none, to where its last question is at the top.
pub(super) fn draw(buffer: &mut Backbuffer, paint: &Paint, thread: &Thread, wanted: Option<i32>, glide: &mut motion::Chase, now: std::time::Instant, animate: bool, width: i32, height: i32) -> Drawn {
    let (theme, fonts, dpi) = (paint.theme, paint.fonts, paint.dpi);
    let px = |dip: i32| scale(dip, dpi);
    let view = room(width, height, dpi);
    let (across, page) = (view.right - view.left, view.bottom - view.top);
    if thread.turns.is_empty() {
        glide.reset();
        draw_empty(buffer, paint, view);
        return Drawn { at: 0, most: 0, page };
    }

    let question_room = across * QUESTION_SHARE.0 / QUESTION_SHARE.1 - px(BUBBLE_PAD_X) * 2;
    let answer_room = across - px(ANSWER_SHORT_DIP);
    let mut pieces: Vec<Piece> = Vec::with_capacity(thread.turns.len() * 2 + 1);
    let mut y = px(TOP_DIP);
    let mut last_question = y;
    for turn in &thread.turns {
        let (w, h) = size(&turn.question, &fonts.body, question_room, false);
        last_question = y;
        pieces.push(Piece { kind: Kind::Question, text: &turn.question, top: y, width: w + px(BUBBLE_PAD_X) * 2, height: h + px(BUBBLE_PAD_Y) * 2 });
        y += h + px(BUBBLE_PAD_Y) * 2 + px(AFTER_QUESTION_DIP);
        let answer = turn.answer.trim();
        let mut add = |kind: Kind, text: &'static str, y: &mut i32| {
            let text: &str = if text.is_empty() { answer } else { text };
            let (w, h) = size(text, if kind == Kind::Note { &fonts.small } else { &fonts.body }, answer_room, kind == Kind::Answer && turn.state == State::Waiting);
            pieces.push(Piece { kind, text, top: *y, width: w, height: h });
            *y += h;
        };
        match turn.state {
            State::Waiting if answer.is_empty() => add(Kind::Note, "Thinking\u{2026}", &mut y),
            State::Failed => add(Kind::Note, "", &mut y),
            State::Stopped => {
                if !answer.is_empty() {
                    add(Kind::Answer, "", &mut y);
                    y += px(6);
                }
                add(Kind::Note, "Stopped", &mut y);
            }
            State::Waiting | State::Done => add(Kind::Answer, "", &mut y),
        }
        y += px(AFTER_TURN_DIP);
    }
    let total = y - px(AFTER_TURN_DIP) + px(BOTTOM_DIP);

    // Left alone, the last question is at the top of the view, with its answer under it. So it
    // can be scrolled that far even when what follows it is short.
    let follow = (last_question - px(TOP_DIP)).max(0);
    let most = (total - page).max(follow);
    let target = wanted.map_or(follow, |at| at.clamp(0, most));
    let least = scale(motion::SCROLL_LEAST_DIP, dpi) as f32;
    let at = glide.aim(target as f32, now, animate, least).round() as i32;

    // What runs up under the search box or down into the footer fades out there, and what would
    // be drawn over either is put back.
    let fade = px(FADE_DIP);
    let above = (at > 0).then(|| buffer.save_rows(0, view.top + fade));
    let below = (total - at > page).then(|| buffer.save_rows(view.bottom - fade, height));
    let clip = RECT { left: 0, top: view.top, right: width, bottom: view.bottom };
    for piece in &pieces {
        let top = view.top + piece.top - at;
        if top >= view.bottom || top + piece.height <= view.top {
            continue;
        }
        match piece.kind {
            Kind::Question => {
                let left = view.right - piece.width;
                buffer.fill_round_rect_alpha(left, top, piece.width, piece.height, px(BUBBLE_RADIUS) as f32, paint.selection.0, paint.selection.1);
                if paint.hc {
                    buffer.stroke_round_rect_alpha(left, top, piece.width, piece.height, px(BUBBLE_RADIUS) as f32, paint.thin as f32, theme.edge, 255);
                }
                with_block(piece.text, &fonts.body, question_room, |block| text::draw_block(buffer, block, theme.text, left + px(BUBBLE_PAD_X), top + px(BUBBLE_PAD_Y), clip));
            }
            Kind::Answer => {
                with_block(piece.text, &fonts.body, answer_room, |block| text::draw_block(buffer, block, theme.text, view.left, top, clip));
            }
            Kind::Note => {
                with_block(piece.text, &fonts.small, answer_room, |block| text::draw_block(buffer, block, theme.secondary, view.left, top, clip));
            }
        }
    }
    if let Some(above) = above {
        buffer.fade_back_up(0, &above, view.top, view.top + fade);
    }
    if let Some(below) = below {
        buffer.fade_back(view.bottom - fade, &below, view.bottom - fade, view.bottom);
    }
    Drawn { at, most, page }
}

/// Before anything is asked: what will be here, and how long it stays. The box above already
/// says to ask, and the footer which model answers.
fn draw_empty(buffer: &mut Backbuffer, paint: &Paint, view: RECT) {
    let (theme, fonts, dpi) = (paint.theme, paint.fonts, paint.dpi);
    let (title_h, sub_h) = (scale(20, dpi), scale(18, dpi));
    let top = (view.top + view.bottom - title_h - sub_h) / 2;
    text::draw(buffer, "Nothing asked yet", &fonts.title, theme.secondary, RECT { top, bottom: top + title_h, ..view }, Align::Center);
    text::draw(buffer, "Answers are written here, in one chat that's kept until you start a new one or quit Orbit", &fonts.small, theme.tertiary, RECT { top: top + title_h, bottom: top + title_h + sub_h, ..view }, Align::Center);
}
