//! The launcher's motion: the selection glides from row to row, a menu rises into place, one page
//! gives way to the next, the bottom edge follows the results, and the list follows the wheel.
//!
//! Only what the pointer does moves. The launcher opens and closes at once, and whatever a key
//! changes is there on the next frame, with nothing gliding after it.
//!
//! None of it holds anything up. What's shown changes underneath at once, keys and clicks act on
//! it straight away, and only the picture catches up, in a tenth of a second or so. Typing never
//! waits on a frame.
//!
//! Frames come from a small thread, `orbit-motion`, that waits for the screen's next refresh with
//! `DwmFlush` and posts [`WM_ORBIT_TICK`]. It sleeps while nothing moves, and never leaves more than
//! one tick waiting, so the launcher's own messages always get their turn between frames. Orbit's
//! forms have a clock of their own, the same kind: see [`FrameClock`].

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::thread::Thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    PostMessageW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW, WM_APP,
};

/// Time for the next frame.
pub const WM_ORBIT_TICK: u32 = WM_APP + 55;

/// The selection gliding to another row.
pub const GLIDE: Duration = Duration::from_millis(110);
/// A menu rising from the footer, or dropping from its button.
pub const MENU: Duration = Duration::from_millis(140);
/// One page giving way to another, or a menu fading as it closes. The old one clears quickly, so
/// two pages' words are never muddled together for more than a frame or two.
pub const CROSSFADE: Duration = Duration::from_millis(100);
/// The bottom edge following the results.
pub const RESIZE: Duration = Duration::from_millis(150);

/// How tightly a list follows the wheel: it closes about two thirds of what's left every this
/// many milliseconds. The same as Orbit's forms, so scrolling feels alike everywhere.
pub const SCROLL_EASE_MS: f32 = 60.0;
/// The slowest a scrolled list arrives, in DIPs a second.
pub const SCROLL_LEAST_DIP: i32 = 160;
/// What the frame that answers the wheel is given, as if a frame had already gone by, so the
/// list is moving in the very frame the wheel turned.
const SCROLL_HEAD_START: f32 = 0.006;

/// Frames come no faster than this, however fast the screen: on one that draws 300 times a
/// second, that's every one of its frames. The launcher takes under a millisecond to draw.
const FRAME_MIN: Duration = Duration::from_micros(3_000);

/// Whether Windows is set to show animations, from Settings → Accessibility → Visual effects.
pub fn windows_animates() -> bool {
    let mut on = windows::core::BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    on.as_bool()
}

/// Fast at first, settling gently: what things moving into place should do.
pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// A touch more decisive than [`ease_out`], for small moves that should feel snappy.
pub fn ease_out_quart(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(4)
}

/// How far along a motion that started at `start` and lasts `length` is, from 0 to 1.
pub fn progress(start: Instant, length: Duration, now: Instant) -> f32 {
    if length.is_zero() {
        return 1.0;
    }
    (now.saturating_duration_since(start).as_secs_f32() / length.as_secs_f32()).clamp(0.0, 1.0)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Where a glide that's at `at` should be `elapsed` seconds on, on its way to `end`. It closes
/// on the end by a share of what's left, about two thirds every `ease_ms`, so it starts fast and
/// eases out, and a new end bends it rather than starting it over. It never goes slower than
/// `least` pixels a second, so the last few pixels arrive at a steady pace instead of creeping in
/// one at a time, and it never passes the end.
pub fn glide_step(at: f32, end: f32, elapsed: f32, ease_ms: f32, least: f32) -> f32 {
    let left = end - at;
    let eased = left.abs() * (1.0 - (-elapsed * 1000.0 / ease_ms.max(1.0)).exp());
    let step = eased.max(least * elapsed);
    if step >= left.abs() || left.abs() < 0.5 { end } else { at + step.copysign(left) }
}

/// A rectangle in fractions of a pixel, so a glide moves smoothly rather than a pixel at a time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rectf {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Rectf {
    pub fn of(rect: RECT) -> Rectf {
        Rectf { left: rect.left as f32, top: rect.top as f32, right: rect.right as f32, bottom: rect.bottom as f32 }
    }

    pub fn to_rect(self) -> RECT {
        RECT { left: self.left.round() as i32, top: self.top.round() as i32, right: self.right.round() as i32, bottom: self.bottom.round() as i32 }
    }

    fn lerp(self, to: Rectf, t: f32) -> Rectf {
        Rectf { left: lerp(self.left, to.left, t), top: lerp(self.top, to.top, t), right: lerp(self.right, to.right, t), bottom: lerp(self.bottom, to.bottom, t) }
    }
}

/// Something that slides from where it was to where it's wanted: a highlight from row to row. Asked
/// each frame where its target is, it starts again from wherever it's got to whenever the target
/// moves, so a held arrow key or a quick pointer never leaves it behind or makes it jump.
#[derive(Default)]
pub struct Glide {
    /// What the target belongs to. A new list, a new query or a scroll means a new one, and the
    /// highlight jumps there rather than sliding across content that's changed under it.
    key: u64,
    from: Option<Rectf>,
    to: Option<Rectf>,
    start: Option<Instant>,
}

impl Glide {
    /// Where to draw it this frame, for a target in this context.
    pub fn aim(&mut self, key: u64, target: RECT, now: Instant, animate: bool) -> Rectf {
        let target = Rectf::of(target);
        if !animate || self.key != key || self.to.is_none() {
            *self = Glide { key, from: Some(target), to: Some(target), start: None };
            return target;
        }
        if self.to != Some(target) {
            let here = self.at(now);
            self.from = Some(here);
            self.to = Some(target);
            self.start = Some(now);
        }
        self.at(now)
    }

    fn at(&self, now: Instant) -> Rectf {
        let (Some(from), Some(to)) = (self.from, self.to) else { return Rectf { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0 } };
        match self.start {
            Some(start) => from.lerp(to, ease_out_quart(progress(start, GLIDE, now))),
            None => to,
        }
    }

    pub fn moving(&self, now: Instant) -> bool {
        self.start.is_some_and(|start| progress(start, GLIDE, now) < 1.0)
    }

    /// Forgets where it was, so the next target is taken at once.
    pub fn reset(&mut self) {
        *self = Glide::default();
    }
}

/// A number that eases to wherever it's last been asked to go, such as the launcher's height.
#[derive(Default)]
pub struct Ease {
    from: f32,
    to: f32,
    start: Option<Instant>,
    set: bool,
}

impl Ease {
    pub fn aim(&mut self, target: f32, length: Duration, now: Instant, animate: bool) -> f32 {
        if !animate || !self.set {
            *self = Ease { from: target, to: target, start: None, set: true };
            return target;
        }
        if self.to != target {
            self.from = self.at(length, now);
            self.to = target;
            self.start = Some(now);
        }
        self.at(length, now)
    }

    fn at(&self, length: Duration, now: Instant) -> f32 {
        match self.start {
            Some(start) => lerp(self.from, self.to, ease_out(progress(start, length, now))),
            None => self.to,
        }
    }

    pub fn moving(&self, length: Duration, now: Instant) -> bool {
        self.start.is_some_and(|start| progress(start, length, now) < 1.0)
    }

    pub fn reset(&mut self) {
        *self = Ease::default();
    }
}

/// A list on its way to where the wheel scrolled it. The list itself is there at once, so keys
/// and clicks never wait: this is how far the picture still is from there, and it closes on
/// nothing, bending to each new turn of the wheel rather than starting over.
#[derive(Default)]
pub struct Slide {
    /// What list this is. Another one, or the same one searched again, is drawn where it is.
    key: u64,
    /// Where the list was scrolled to when last drawn.
    at: Option<usize>,
    /// How far below its place the list is drawn, in pixels. Less than nothing is above it.
    shift: f32,
    /// The same for the selection's highlight, which isn't always the same distance: scrolling
    /// can push it onto another row, and then it has less far to go than the rows do.
    lift: f32,
    /// Where the highlight's own place was when last drawn.
    seen: Option<i32>,
    /// The list was scrolled since the last frame, and the highlight has yet to hear of it.
    turned: bool,
    least: f32,
    last: Option<Instant>,
}

impl Slide {
    /// How far below its place to draw the list this frame, in pixels. `span` says how far apart
    /// two scroll positions are, and `least` is the slowest it arrives, in pixels a second.
    pub fn aim(&mut self, key: u64, scroll: usize, span: impl FnOnce(usize, usize) -> i32, now: Instant, animate: bool, least: f32) -> i32 {
        let Some(was) = self.at.filter(|_| animate && self.key == key) else {
            *self = Slide { key, at: Some(scroll), ..Slide::default() };
            return 0;
        };
        if let Some(last) = self.last {
            let elapsed = now.saturating_duration_since(last).as_secs_f32();
            self.shift = glide_step(self.shift, 0.0, elapsed, SCROLL_EASE_MS, least);
            self.lift = glide_step(self.lift, 0.0, elapsed, SCROLL_EASE_MS, least);
        }
        self.last = Some(now);
        self.least = least;
        self.turned = was != scroll;
        if self.turned {
            // What's drawn stays where it was, and sets off from there.
            self.shift = glide_step(self.shift + span(was, scroll) as f32, 0.0, SCROLL_HEAD_START, SCROLL_EASE_MS, least);
            self.at = Some(scroll);
        }
        self.shift.round() as i32
    }

    /// How far below its place to draw the selection's highlight, whose place this frame starts
    /// at `top`. After a scroll it carries on from where it was, whichever row it's on now: with
    /// its row if that's the same one, and hardly moving if the scroll pushed it onto the next.
    pub fn carry(&mut self, top: i32) -> i32 {
        if self.turned {
            self.turned = false;
            self.lift = match self.seen {
                Some(seen) => glide_step(seen as f32 + self.lift - top as f32, 0.0, SCROLL_HEAD_START, SCROLL_EASE_MS, self.least),
                None => self.shift,
            };
        }
        self.seen = Some(top);
        self.lift.round() as i32
    }

    /// There's no highlight this frame.
    pub fn carry_nothing(&mut self) {
        self.turned = false;
        self.seen = None;
        self.lift = 0.0;
    }

    /// How far below its place the list was last drawn.
    pub fn shift(&self) -> i32 {
        self.shift.round() as i32
    }

    pub fn moving(&self) -> bool {
        self.shift != 0.0 || self.lift != 0.0
    }

    /// The list is where it's scrolled to, at once.
    pub fn reset(&mut self) {
        *self = Slide::default();
    }
}

/// The last frame of one page, fading out over the first frames of the next.
pub struct Crossfade {
    pub pixels: Vec<u32>,
    pub width: i32,
    pub height: i32,
    pub start: Instant,
}

impl Crossfade {
    /// How much of the old picture still shows, from 1 to 0.
    pub fn remaining(&self, now: Instant) -> f32 {
        1.0 - ease_out_quart(progress(self.start, CROSSFADE, now))
    }
}

/// Everything in the launcher that's on its way somewhere.
#[derive(Default)]
pub struct Motion {
    pub selection: Glide,
    pub menu_selection: Glide,
    /// The typing test's caret, from letter to letter.
    pub caret: Glide,
    /// Which menu is showing, and when it began to appear, if it's still coming.
    pub menu_open: Option<(u64, Option<Instant>)>,
    /// The launcher's height, in pixels.
    pub height: Ease,
    pub crossfade: Option<Crossfade>,
    /// The list, following the wheel.
    pub scroll: Slide,
    /// What page was drawn last, to tell when another has replaced it.
    pub page: Option<u64>,
    /// The last frame drawn wasn't the final one: something was still on its way.
    pub unsettled: bool,
}

impl Motion {
    /// Whether anything drawn inside the launcher is still on its way.
    pub fn moving(&self, now: Instant) -> bool {
        self.selection.moving(now)
            || self.menu_selection.moving(now)
            || self.caret.moving(now)
            || self.menu_open.is_some_and(|(_, start)| start.is_some_and(|start| progress(start, MENU, now) < 1.0))
            || self.height.moving(RESIZE, now)
            || self.crossfade.as_ref().is_some_and(|fade| fade.remaining(now) > 0.0)
            || self.scroll.moving()
    }

    /// Whether frames are still needed, to draw again.
    pub fn busy(&self) -> bool {
        self.unsettled
    }

    /// How far a menu has come in, from 0 to 1.
    pub fn menu_in(&self, now: Instant) -> f32 {
        match self.menu_open {
            Some((_, Some(start))) => ease_out(progress(start, MENU, now)),
            _ => 1.0,
        }
    }

    /// Everything to where it's going, at once, as when the launcher opens.
    pub fn settle(&mut self) {
        self.selection.reset();
        self.menu_selection.reset();
        self.caret.reset();
        self.menu_open = None;
        self.height.reset();
        self.crossfade = None;
        self.scroll.reset();
        self.page = None;
        self.unsettled = false;
    }
}

/// A key for a glide or a page, from the things that make it what it is, such as a tuple of them.
pub fn key(parts: impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    parts.hash(&mut hasher);
    hasher.finish()
}

// The frame clocks.

/// A clock that ticks in step with the screen: a small thread that waits for each refresh with
/// `DwmFlush` and posts a message to a window. It sleeps while nothing wants frames, and never
/// leaves more than one tick waiting, so the window's other messages always get their turn, and a
/// frame that takes longer than a refresh just means the next one is skipped.
pub struct FrameClock {
    name: &'static str,
    /// The least time between frames, so a very fast screen doesn't cost more than it shows.
    floor: Duration,
    /// The window ticks go to, and the message they are.
    target: AtomicIsize,
    message: AtomicU32,
    /// Frames are wanted.
    wanted: AtomicBool,
    /// A tick has been posted and not yet handled.
    pending: AtomicBool,
    /// The thread that keeps time, once there is one.
    thread: Mutex<Option<Thread>>,
}

/// Between frames when the compositor can't be waited on: the pace of an ordinary screen, rather
/// than as fast as the floor allows with nothing to keep in step with.
const UNSYNCED_FRAME: Duration = Duration::from_millis(16);

/// How many frames a second Windows is composing just now, counted over a few of them. With
/// the display asleep it's about four, and then nothing can be said about how smoothly
/// anything moves. For the tools that time and check things moving, which nobody watches.
pub fn composed_a_second() -> f64 {
    let began = Instant::now();
    let mut flushes = 0u32;
    while flushes < 3 && began.elapsed() < Duration::from_millis(300) {
        if unsafe { windows::Win32::Graphics::Dwm::DwmFlush() }.is_err() {
            return 0.0;
        }
        flushes += 1;
    }
    f64::from(flushes) / began.elapsed().as_secs_f64().max(0.001)
}

/// Fewer frames a second than any display that's on shows.
pub const DISPLAY_ASLEEP_BELOW: f64 = 20.0;

impl FrameClock {
    pub const fn new(name: &'static str, floor: Duration) -> FrameClock {
        FrameClock { name, floor, target: AtomicIsize::new(0), message: AtomicU32::new(0), wanted: AtomicBool::new(false), pending: AtomicBool::new(false), thread: Mutex::new(None) }
    }

    /// Asks for `message` to be posted to `window` each frame until [`FrameClock::stop`]. False
    /// if there's no thread to keep time and one can't be started, in which case nothing is
    /// wanted and no frames will come: the next call tries again.
    pub fn want_frames(&'static self, window: HWND, message: u32) -> bool {
        self.target.store(window.0 as isize, Ordering::Relaxed);
        self.message.store(message, Ordering::Relaxed);
        let mut thread = self.thread.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if thread.is_none() {
            *thread = std::thread::Builder::new().name(self.name.into()).spawn(move || self.run()).ok().map(|handle| handle.thread().clone());
        }
        let Some(thread) = thread.as_ref() else { return false };
        if !self.wanted.swap(true, Ordering::AcqRel) {
            thread.unpark();
        }
        true
    }

    /// No more frames are needed.
    pub fn stop(&self) {
        self.wanted.store(false, Ordering::Release);
    }

    /// Whether frames are being asked for.
    pub fn wanted(&self) -> bool {
        self.wanted.load(Ordering::Acquire)
    }

    /// A tick has been handled, so the next can be sent.
    pub fn tick_done(&self) {
        self.pending.store(false, Ordering::Release);
    }

    fn run(&self) {
        let mut last = Instant::now();
        loop {
            while !self.wanted.load(Ordering::Acquire) {
                std::thread::park();
            }
            // The next refresh, or a later one on a screen faster than frames are worth drawing.
            loop {
                let before = Instant::now();
                let flushed = unsafe { windows::Win32::Graphics::Dwm::DwmFlush() }.is_ok();
                let now = Instant::now();
                // If the compositor can't be waited on at all, there's no screen to keep in step
                // with: a plain, steady pace instead, however long it took to say so.
                if !flushed {
                    std::thread::sleep(self.floor.max(UNSYNCED_FRAME).saturating_sub(now.duration_since(last)));
                    break;
                }
                if now.duration_since(last) >= self.floor {
                    break;
                }
                // Nothing being drawn can make the compositor answer at once. Don't spin on it.
                if now.duration_since(before) < Duration::from_micros(500) {
                    std::thread::sleep(self.floor.saturating_sub(now.duration_since(last)));
                    break;
                }
            }
            last = Instant::now();
            if !self.wanted.load(Ordering::Acquire) || self.pending.swap(true, Ordering::AcqRel) {
                continue;
            }
            let window = HWND(self.target.load(Ordering::Relaxed) as *mut _);
            if unsafe { PostMessageW(Some(window), self.message.load(Ordering::Relaxed), WPARAM(0), LPARAM(0)) }.is_err() {
                self.pending.store(false, Ordering::Release);
            }
        }
    }
}

/// The launcher's clock.
static CLOCK: FrameClock = FrameClock::new("orbit-motion", FRAME_MIN);

/// Asks for frames to be sent to `window` until [`stop`] is called.
pub fn want_frames(window: HWND) {
    let _ = CLOCK.want_frames(window, WM_ORBIT_TICK);
}

/// No more frames are needed.
pub fn stop() {
    CLOCK.stop();
}

/// A tick has been handled, so the next can be sent.
pub fn tick_done() {
    CLOCK.tick_done();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(top: i32) -> RECT {
        RECT { left: 10, top, right: 300, bottom: top + 44 }
    }

    #[test]
    fn a_glide_starts_where_it_was_and_ends_on_the_target() {
        let mut glide = Glide::default();
        let start = Instant::now();
        assert_eq!(glide.aim(1, rect(0), start, true).to_rect(), rect(0), "the first target is taken at once");
        let first = glide.aim(1, rect(44), start, true);
        assert_eq!(first.to_rect(), rect(0), "it starts where it was");
        let halfway = glide.aim(1, rect(44), start + GLIDE / 2, true);
        assert!(halfway.top > 22.0 && halfway.top < 44.0, "eased: well past half way at half time, {}", halfway.top);
        assert_eq!(glide.aim(1, rect(44), start + GLIDE, true).to_rect(), rect(44));
        assert!(!glide.moving(start + GLIDE));
    }

    #[test]
    fn a_glide_turns_from_wherever_it_has_got_to() {
        let mut glide = Glide::default();
        let start = Instant::now();
        glide.aim(1, rect(0), start, true);
        glide.aim(1, rect(88), start, true);
        let partway = glide.aim(1, rect(88), start + GLIDE / 4, true);
        // A new target halfway there sets off from the highlight, not from either row.
        let turned = glide.aim(1, rect(0), start + GLIDE / 4, true);
        assert_eq!(turned, partway);
        assert!(glide.moving(start + GLIDE / 4));
    }

    #[test]
    fn a_new_list_or_no_motion_jumps() {
        let mut glide = Glide::default();
        let start = Instant::now();
        glide.aim(1, rect(0), start, true);
        assert_eq!(glide.aim(2, rect(132), start, true).to_rect(), rect(132), "another list");
        assert_eq!(glide.aim(2, rect(0), start, false).to_rect(), rect(0), "animations off");
        assert!(!glide.moving(start));
    }

    #[test]
    fn an_ease_follows_its_target_and_settles() {
        let mut height = Ease::default();
        let start = Instant::now();
        assert_eq!(height.aim(500.0, RESIZE, start, true), 500.0);
        assert_eq!(height.aim(200.0, RESIZE, start, true), 500.0);
        let middle = height.aim(200.0, RESIZE, start + RESIZE / 2, true);
        assert!(middle < 350.0 && middle > 200.0, "{middle}");
        assert_eq!(height.aim(200.0, RESIZE, start + RESIZE, true), 200.0);
        assert!(!height.moving(RESIZE, start + RESIZE));
    }

    #[test]
    fn an_old_page_is_mostly_gone_within_two_frames() {
        let start = Instant::now();
        let fade = Crossfade { pixels: Vec::new(), width: 0, height: 0, start };
        assert_eq!(fade.remaining(start), 1.0);
        assert!(fade.remaining(start + Duration::from_millis(33)) < 0.25, "{}", fade.remaining(start + Duration::from_millis(33)));
        assert_eq!(fade.remaining(start + CROSSFADE), 0.0);
    }

    /// Rows of 44 pixels.
    fn rows_apart(from: usize, to: usize) -> i32 {
        (to as i32 - from as i32) * 44
    }

    #[test]
    fn a_scrolled_list_sets_off_from_where_it_was_and_arrives() {
        let mut slide = Slide::default();
        let start = Instant::now();
        assert_eq!(slide.aim(1, 0, rows_apart, start, true, 160.0), 0, "the first sight of a list is where it is");
        let first = slide.aim(1, 2, rows_apart, start, true, 160.0);
        assert!(first > 70 && first < 88, "two rows down, it's drawn nearly where it was, and already moving: {first}");
        let later = slide.aim(1, 2, rows_apart, start + Duration::from_millis(60), true, 160.0);
        assert!(later > 15 && later < 40, "about two thirds of the way after one ease: {later}");
        assert!(slide.moving());
        assert_eq!(slide.aim(1, 2, rows_apart, start + Duration::from_millis(500), true, 160.0), 0);
        assert!(!slide.moving(), "and then it's there");
    }

    #[test]
    fn another_turn_of_the_wheel_bends_a_scroll_rather_than_restarting_it() {
        let mut slide = Slide::default();
        let start = Instant::now();
        slide.aim(1, 0, rows_apart, start, true, 160.0);
        slide.aim(1, 2, rows_apart, start, true, 160.0);
        let partway = slide.aim(1, 2, rows_apart, start + Duration::from_millis(30), true, 160.0);
        let turned = slide.aim(1, 4, rows_apart, start + Duration::from_millis(30), true, 160.0);
        assert!(turned > partway + 70 && turned < partway + 88, "two more rows are added to what was left: {partway} then {turned}");
        // And back the other way, past where it started.
        let back = slide.aim(1, 0, rows_apart, start + Duration::from_millis(30), true, 160.0);
        assert!(back < 0, "scrolled back up, the list is above its place and comes down: {back}");
    }

    #[test]
    fn a_key_or_another_list_puts_a_scroll_where_it_is() {
        let mut slide = Slide::default();
        let start = Instant::now();
        slide.aim(1, 0, rows_apart, start, true, 160.0);
        slide.aim(1, 2, rows_apart, start, true, 160.0);
        assert_eq!(slide.aim(1, 3, rows_apart, start, false, 160.0), 0, "a key scrolled it");
        assert!(!slide.moving());
        slide.aim(1, 5, rows_apart, start, true, 160.0);
        assert_eq!(slide.aim(2, 0, rows_apart, start, true, 160.0), 0, "another list");
        assert!(!slide.moving());
    }

    #[test]
    fn the_highlight_stays_with_its_row_or_stays_put() {
        let start = Instant::now();
        // The selected row is the same one, 88 pixels higher: the highlight rides up with it.
        let mut slide = Slide::default();
        slide.aim(1, 0, rows_apart, start, true, 160.0);
        assert_eq!(slide.carry(300), 0);
        let shift = slide.aim(1, 2, rows_apart, start, true, 160.0);
        assert_eq!(slide.carry(300 - 88), shift, "exactly as far from its place as the rows are");
        let shift = slide.aim(1, 2, rows_apart, start + Duration::from_millis(40), true, 160.0);
        assert_eq!(slide.carry(300 - 88), shift, "all the way there");
        // The selection was on the top row, which scrolled away, so it's on the new top row: the
        // highlight's place hasn't moved, and nor does it, while the rows go by under it.
        let mut slide = Slide::default();
        slide.aim(1, 0, rows_apart, start, true, 160.0);
        assert_eq!(slide.carry(70), 0);
        assert!(slide.aim(1, 2, rows_apart, start, true, 160.0) > 0);
        assert_eq!(slide.carry(70), 0);
    }

    #[test]
    fn nothing_is_busy_once_everything_has_arrived() {
        let mut motion = Motion::default();
        let start = Instant::now();
        motion.selection.aim(1, rect(0), start, true);
        motion.selection.aim(1, rect(44), start, true);
        motion.menu_open = Some((1, Some(start)));
        assert!(motion.moving(start));
        assert!(!motion.moving(start + Duration::from_secs(1)));
    }
}
