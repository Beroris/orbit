//! Native forms that match the launcher: real Win32 controls, so tabbing, screen readers and text
//! editing behave as Windows users expect, painted in Orbit's colours.
//!
//! Buttons and switches are real `BUTTON` controls drawn through `NM_CUSTOMDRAW`, which keeps
//! their role, state and hot tracking. Text boxes are borderless, sitting on a rounded field the
//! parent paints. Drop-downs are real `COMBOBOX` controls whose closed face is painted here,
//! and whose open list is a popup of Orbit's own. These windows are opened rarely, so their cost appears only when they're used.

use crate::gfx::{Backbuffer, create_font, create_font_smooth, create_icon_font, delete_font};
use crate::ui::Theme;
use crate::util::wide;
use std::cell::Cell;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Controls::{
    BST_CHECKED, BST_UNCHECKED, CDDS_PREPAINT, COMBOBOXINFO, GetComboBoxInfo, CDIS_DISABLED, CDIS_FOCUS, CDIS_HOT, CDIS_SELECTED, CDRF_SKIPDEFAULT, DRAWITEMSTRUCT, EM_GETLINECOUNT, EM_SETCUEBANNER, NM_CUSTOMDRAW,
    NMCUSTOMDRAW, NMHDR, ODS_COMBOBOXEDIT, ODS_SELECTED, ODT_COMBOBOX, SetWindowTheme, ShowScrollBar,
};
use windows::Win32::System::SystemServices::{SS_CENTERIMAGE, SS_NOPREFIX};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetFocus, GetKeyState, IsWindowEnabled, ReleaseCapture, SetCapture, SetFocus, VK_BACK, VK_CONTROL, VK_DOWN, VK_END, VK_ESCAPE, VK_F4, VK_HOME, VK_MENU, VK_NEXT, VK_PRIOR, VK_RETURN, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

pub fn scale(value: i32, dpi: u32) -> i32 {
    (value * dpi as i32 + 48) / 96
}

/// Quieter text: descriptions and hints.
pub const ID_NOTE: i32 = 9001;
/// Messages about what just happened.
const ID_STATUS_TEXT: i32 = 9002;
/// From a card's edge to what's on it.
const CARD_PAD_DIP: i32 = 16;
/// Extra room at the left of a search box.
const SEARCH_GLASS_DIP: i32 = 18;

/// Corner sizes, at 96 DPI. Everything scales through `px()`.
pub const RADIUS_CARD: i32 = 14;
pub const RADIUS_FIELD: i32 = 10;
pub const RADIUS_SELECTION: i32 = 10;
pub const RADIUS_ROW: i32 = 6;

/// Height of a row in a managed list.
pub const MANAGED_ROW_DIP: i32 = 54;
/// Every drop-down and the launcher's shortcut are this wide, so that they line up.
pub const COMBO_DIP: i32 = 220;
/// Every button at the right of a titled row is this wide, for the same reason.
const ACTION_BUTTON_DIP: i32 = 120;

thread_local! {
    /// Set by the developer preview. Forms then appear off-screen and never take focus.
    static PREVIEW: Cell<bool> = const { Cell::new(false) };
    /// The last form shown, for the developer preview to capture.
    static LAST_FORM: Cell<Option<HWND>> = const { Cell::new(None) };
    /// Set with `PREVIEW` when the preview runs on a desktop of its own, which nobody sees. Its
    /// forms are then really on that screen, with the focus, so that what they do can be checked
    /// without anything showing or taking the keyboard.
    static UNSEEN: Cell<bool> = const { Cell::new(false) };
    /// Set with `UNSEEN` to let a preview's forms move as well, for timing them.
    static PREVIEW_MOVES: Cell<bool> = const { Cell::new(false) };
    /// The dots per inch a preview draws at instead of the screen's, to see and time other scales.
    static PREVIEW_DPI: Cell<Option<u32>> = const { Cell::new(None) };
}

pub fn set_preview(on: bool) {
    PREVIEW.with(|cell| cell.set(on));
}

pub fn set_unseen(on: bool) {
    UNSEEN.with(|cell| cell.set(on));
}

pub fn is_unseen() -> bool {
    UNSEEN.with(|cell| cell.get())
}

pub fn set_preview_moves(on: bool) {
    PREVIEW_MOVES.with(|cell| cell.set(on));
}

pub fn set_preview_dpi(dpi: u32) {
    PREVIEW_DPI.with(|cell| cell.set(Some(dpi)));
}

pub fn preview_dpi() -> Option<u32> {
    PREVIEW_DPI.with(|cell| cell.get())
}

/// Settings' small motions: a switch's knob sliding across, a picker's chosen part gliding to
/// the next, and hover fills fading in. Each control paints with [`follow`], which eases from
/// where a value was toward where it now should be, and a clock in step with the screen repaints
/// only the controls still moving, once each time the screen draws. Nothing waits on it: the
/// control's state changes at once, and only the picture catches up.
pub mod motion {
    use super::*;
    use std::time::{Duration, Instant};

    /// Hover fills fading in or out.
    pub const HOVER: Duration = Duration::from_millis(120);
    /// A switch's knob, or a picker's chosen part, moving across.
    pub const SLIDE: Duration = Duration::from_millis(150);
    /// The sidebar's selection gliding to another page.
    pub const GLIDE: Duration = Duration::from_millis(130);
    /// The outline a search leaves on a row, coming and going.
    pub const FADE: Duration = Duration::from_millis(180);

    /// How long a list row's hover takes: in quickly, so a sweep down a list doesn't leave a
    /// trail, and out at the usual pace.
    pub fn row(lit: bool) -> Duration {
        if lit { Duration::from_millis(60) } else { HOVER }
    }

    /// A keyboard focus ring shows at once, as Windows' own do, and fades only as it goes.
    pub fn ring(shown: bool) -> Duration {
        if shown { Duration::ZERO } else { HOVER }
    }

    /// Frames come no faster than this, however fast the screen: on one that draws 300 times a
    /// second, that's every one of its frames.
    const FRAME_MIN: Duration = Duration::from_micros(3_000);
    /// The forms' frame clock, and the message it posts to a hidden window of theirs. One for
    /// the whole app, posting to a window that belongs to one thread: forms are only ever made
    /// on the main thread.
    static CLOCK: crate::motion::FrameClock = crate::motion::FrameClock::new("orbit-form-motion", FRAME_MIN);
    const WM_FORM_FRAME: u32 = WM_APP + 71;

    struct Track {
        hwnd: HWND,
        key: u32,
        from: f32,
        to: f32,
        start: Instant,
        length: Duration,
        /// Its last frame, exactly on its target, has been drawn.
        resting: bool,
        /// What to repaint while it moves, when it's drawn by another window, such as a text
        /// box's field by the page it sits on: that window, and where. Otherwise `hwnd` itself.
        area: Option<(HWND, RECT)>,
    }

    impl Track {
        fn now(&self, at: Instant) -> f32 {
            let t = crate::motion::progress(self.start, self.length, at);
            self.from + (self.to - self.from) * crate::motion::ease_out(t)
        }

        fn moving(&self, at: Instant) -> bool {
            at.saturating_duration_since(self.start) < self.length
        }
    }

    thread_local! {
        static TRACKS: std::cell::RefCell<Vec<Track>> = const { std::cell::RefCell::new(Vec::new()) };
        static ALLOWED: Cell<bool> = const { Cell::new(true) };
        /// What Windows last said about its animation effects, and when.
        static WINDOWS_ANIMATES: Cell<Option<(bool, Instant)>> = const { Cell::new(None) };
        /// A plain timer is standing in for the clock, which couldn't start.
        static TIMED: Cell<bool> = const { Cell::new(false) };
        /// The checks' way of seeing what happens when the clock can't start.
        #[cfg(debug_assertions)]
        static NO_CLOCK: Cell<bool> = const { Cell::new(false) };
        /// The hidden window that frames are posted to.
        static FRAMES: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
        /// Windows with something else to move on each frame, such as a page gliding to where
        /// the wheel sent it: what moves it along, which says whether it's still moving.
        static DRIVEN: std::cell::RefCell<Vec<(HWND, fn(HWND) -> bool)>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// Whether Settings moves at all: its own Animations switch, and Windows' animation effects.
    pub fn set_allowed(allowed: bool) {
        ALLOWED.with(|cell| cell.set(allowed));
    }

    /// Whether things move: the Animations switch, Windows' animation effects, and not a preview.
    pub fn enabled() -> bool {
        ALLOWED.with(|cell| cell.get()) && (!is_preview() || PREVIEW_MOVES.with(|cell| cell.get())) && windows_animates()
    }

    /// Whether Windows' own animation effects are on. Every control asks as it paints, many
    /// times a frame, so the answer is kept for a moment rather than asked of Windows each time.
    fn windows_animates() -> bool {
        const KEPT_FOR: Duration = Duration::from_millis(500);
        let now = Instant::now();
        WINDOWS_ANIMATES.with(|cell| match cell.get() {
            Some((on, asked)) if now.saturating_duration_since(asked) < KEPT_FOR => on,
            _ => {
                let on = crate::motion::windows_animates();
                cell.set(Some((on, now)));
                on
            }
        })
    }

    /// Long enough ago that a track started then has finished, and its last frame is drawn.
    fn settled(at: Instant, length: Duration) -> Instant {
        at.checked_sub(length + Duration::from_millis(100)).unwrap_or(at)
    }

    /// Puts `key` of `hwnd` at `value` at once, so the next change moves from there.
    pub fn settle(hwnd: HWND, key: u32, value: f32) {
        let at = Instant::now();
        TRACKS.with(|tracks| {
            let mut tracks = tracks.borrow_mut();
            match tracks.iter_mut().find(|track| track.hwnd == hwnd && track.key == key) {
                Some(track) => {
                    track.from = value;
                    track.to = value;
                    track.start = settled(at, track.length);
                    track.resting = true;
                }
                None => tracks.push(Track { hwnd, key, from: value, to: value, start: settled(at, HOVER), length: HOVER, resting: true, area: None }),
            }
        });
    }

    /// Forgets the motions of windows that have gone, as when a form closes.
    pub fn prune() {
        TRACKS.with(|tracks| tracks.borrow_mut().retain(|track| unsafe { IsWindow(Some(track.hwnd)).as_bool() }));
    }

    /// The windows whose `key` `painter` draws, and where.
    pub fn painted_by(painter: HWND, key: u32) -> Vec<(HWND, RECT)> {
        TRACKS.with(|tracks| {
            tracks.borrow().iter().filter(|track| track.key == key).filter_map(|track| track.area.filter(|area| area.0 == painter).map(|area| (track.hwnd, area.1))).collect()
        })
    }

    /// Where `key` of `hwnd` shows now, on its way to `target` over `length`. The first time
    /// it's asked, it's at the target already, so nothing moves as a window opens.
    pub fn follow(hwnd: HWND, key: u32, target: f32, length: Duration) -> f32 {
        follow_with(hwnd, key, target, length, None)
    }

    /// Like `follow`, for something of `hwnd`'s that `painter` draws, in `area` of it.
    pub fn follow_in(hwnd: HWND, key: u32, target: f32, length: Duration, painter: HWND, area: RECT) -> f32 {
        follow_with(hwnd, key, target, length, Some((painter, area)))
    }

    /// Repaints whatever draws `hwnd`'s motions, as when what they follow has just changed.
    pub fn repaint(hwnd: HWND) {
        let areas: Vec<Option<(HWND, RECT)>> = TRACKS.with(|tracks| tracks.borrow().iter().filter(|track| track.hwnd == hwnd).map(|track| track.area).collect());
        if areas.is_empty() {
            invalidate(hwnd, None);
        }
        for area in areas {
            invalidate(hwnd, area);
        }
    }

    fn invalidate(hwnd: HWND, area: Option<(HWND, RECT)>) {
        unsafe {
            match area {
                Some((painter, rect)) => {
                    let _ = InvalidateRect(Some(painter), Some(&rect), false);
                }
                None => {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
        }
    }

    fn follow_with(hwnd: HWND, key: u32, target: f32, length: Duration, area: Option<(HWND, RECT)>) -> f32 {
        let at = Instant::now();
        let allowed = enabled();
        TRACKS.with(|tracks| {
            let mut tracks = tracks.borrow_mut();
            let found = tracks.iter().position(|track| track.hwnd == hwnd && track.key == key);
            let Some(index) = found else {
                tracks.push(Track { hwnd, key, from: target, to: target, start: settled(at, length), length, resting: true, area });
                return target;
            };
            let track = &mut tracks[index];
            if area.is_some() {
                track.area = area;
            }
            if !allowed {
                let area = track.area;
                *track = Track { hwnd, key, from: target, to: target, start: settled(at, length), length, resting: true, area };
                return target;
            }
            if (track.to - target).abs() > f32::EPSILON {
                // Turning back part way carries on from where it is, rather than jumping.
                track.from = track.now(at);
                track.to = target;
                track.start = at;
                track.length = length;
                track.resting = false;
                // With no frames to be had, it's where it's going already.
                if !start_frames() {
                    track.from = target;
                    track.resting = true;
                }
            }
            track.now(at)
        })
    }

    /// For the checks: goes without the clock, as if its thread couldn't be started.
    #[cfg(debug_assertions)]
    pub fn set_clock_off(off: bool) {
        NO_CLOCK.with(|cell| cell.set(off));
    }

    /// For the checks: how long `key` of `hwnd` has been on its way, if it's moving.
    #[cfg(debug_assertions)]
    pub fn under_way_for(hwnd: HWND, key: u32) -> Option<Duration> {
        TRACKS.with(|tracks| tracks.borrow().iter().find(|track| track.hwnd == hwnd && track.key == key && !track.resting).map(|track| Instant::now().saturating_duration_since(track.start)))
    }

    /// Where `key` of `hwnd` set off from and where it's going, if it has ever been followed.
    pub fn span(hwnd: HWND, key: u32) -> Option<(f32, f32)> {
        TRACKS.with(|tracks| tracks.borrow().iter().find(|track| track.hwnd == hwnd && track.key == key).map(|track| (track.from, track.to)))
    }

    /// Calls `step` for `hwnd` on each frame from now on, in step with the screen and with the
    /// controls' own motions, for as long as it returns true and the window lasts. A window has
    /// one such step at a time. False if no frames can be had, and `step` will never be called:
    /// whatever was to move should be put where it's going at once.
    pub fn drive(hwnd: HWND, step: fn(HWND) -> bool) -> bool {
        if !start_frames() {
            return false;
        }
        DRIVEN.with(|driven| {
            let mut driven = driven.borrow_mut();
            driven.retain(|entry| entry.0 != hwnd);
            driven.push((hwnd, step));
        });
        true
    }

    /// Takes the time since `since` out of every motion still under way, as if it hadn't passed.
    /// For after something that held the window up, such as laying out and drawing a whole new
    /// page: what was moving carries on from where it was, rather than jumping on by as far as
    /// it would have gone meanwhile.
    pub fn hold_since(since: Instant) {
        let held = Instant::now().saturating_duration_since(since);
        TRACKS.with(|tracks| {
            for track in tracks.borrow_mut().iter_mut().filter(|track| !track.resting) {
                // Not from before it began, for one that began while the window was held up.
                track.start = (track.start + held).min(Instant::now());
            }
        });
    }

    /// Whether this message is one of the frames that move things along, for timing them.
    pub fn is_frame(message: &MSG) -> bool {
        message.message == WM_FORM_FRAME && message.hwnd == FRAMES.with(|cell| cell.get())
    }

    /// Forgets a control's motions, as when it goes away.
    pub fn forget(hwnd: HWND) {
        TRACKS.with(|tracks| tracks.borrow_mut().retain(|track| track.hwnd != hwnd));
    }

    /// The hidden window frames are posted to, made the first time something moves.
    fn frame_window() -> HWND {
        let window = FRAMES.with(|cell| cell.get());
        if !window.is_invalid() {
            return window;
        }
        unsafe {
            let module = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).unwrap_or_default();
            let class = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(frame_proc),
                hInstance: module.into(),
                lpszClassName: w!("OrbitFormFrames"),
                ..Default::default()
            };
            // Registered already, the second time a thread asks.
            let _ = RegisterClassExW(&class);
            let window = CreateWindowExW(WINDOW_EX_STYLE(0), w!("OrbitFormFrames"), None, WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(module.into()), None).unwrap_or_default();
            FRAMES.with(|cell| cell.set(window));
            window
        }
    }

    unsafe extern "system" fn frame_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if message == WM_FORM_FRAME {
            frame();
            // Only now can the next be sent, so a frame that runs long skips one rather than
            // leaving another queued behind it.
            CLOCK.tick_done();
            return LRESULT(0);
        }
        if message == WM_TIMER && wparam.0 == FRAME_TIMER {
            frame();
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    /// The timer that stands in for the clock, and how often it ticks.
    const FRAME_TIMER: usize = 1;
    const FRAME_TIMER_MS: u32 = 16;

    /// Has frames come from now on. False if they can't.
    fn start_frames() -> bool {
        if CLOCK.wanted() || TIMED.with(|cell| cell.get()) {
            return true;
        }
        let window = frame_window();
        if window.is_invalid() {
            return false;
        }
        #[cfg(debug_assertions)]
        let clock = !NO_CLOCK.with(|cell| cell.get());
        #[cfg(not(debug_assertions))]
        let clock = true;
        if clock && CLOCK.want_frames(window, WM_FORM_FRAME) {
            return true;
        }
        // No thread to keep time with the screen, so a plain timer does instead: not as smooth,
        // but everything still arrives.
        let timed = unsafe { SetTimer(Some(window), FRAME_TIMER, FRAME_TIMER_MS, None) } != 0;
        TIMED.with(|cell| cell.set(timed));
        timed
    }

    fn stop_frames() {
        CLOCK.stop();
        if TIMED.with(|cell| cell.replace(false)) {
            unsafe {
                let _ = KillTimer(Some(FRAMES.with(|cell| cell.get())), FRAME_TIMER);
            }
        }
    }

    /// One frame: whatever is driven moves on, every control still moving is repainted, and all
    /// of it is drawn there and then, so the whole frame reaches the screen together.
    fn frame() {
        let driven: Vec<(HWND, fn(HWND) -> bool)> = DRIVEN.with(|driven| driven.borrow().clone());
        let mut done = Vec::new();
        for (hwnd, step) in driven {
            if !unsafe { IsWindow(Some(hwnd)) }.as_bool() || !step(hwnd) {
                done.push((hwnd, step as usize));
            }
        }
        DRIVEN.with(|driven| driven.borrow_mut().retain(|entry| !done.contains(&(entry.0, entry.1 as usize))));
        let at = Instant::now();
        let mut moving: Vec<(HWND, Option<(HWND, RECT)>)> = Vec::new();
        TRACKS.with(|tracks| {
            let mut tracks = tracks.borrow_mut();
            tracks.retain(|track| unsafe { IsWindow(Some(track.hwnd)).as_bool() });
            for track in tracks.iter_mut() {
                if track.resting {
                    continue;
                }
                // One more frame after the end, so it settles exactly on its target.
                track.resting = !track.moving(at);
                let paint = (track.hwnd, track.area);
                if !moving.contains(&paint) {
                    moving.push(paint);
                }
            }
        });
        let mut painters: Vec<HWND> = Vec::new();
        for (hwnd, area) in &moving {
            invalidate(*hwnd, *area);
            let painter = area.map_or(*hwnd, |area| area.0);
            if !painters.contains(&painter) {
                painters.push(painter);
            }
        }
        for painter in painters {
            unsafe {
                let _ = UpdateWindow(painter);
            }
        }
        if moving.is_empty() && DRIVEN.with(|driven| driven.borrow().is_empty()) {
            stop_frames();
        }
    }
}

pub fn is_preview() -> bool {
    PREVIEW.with(|cell| cell.get())
}

pub fn last_form() -> Option<HWND> {
    LAST_FORM.with(|cell| cell.get())
}

/// Where a form's window starts: wherever Windows likes, or far off-screen in a preview.
pub fn form_origin() -> (i32, i32) {
    if is_unseen() {
        (40, 40)
    } else if is_preview() {
        (-20000, -20000)
    } else {
        (CW_USEDEFAULT, CW_USEDEFAULT)
    }
}

/// Extended styles for a form's window. A preview must never be able to take focus.
pub fn form_ex_style() -> WINDOW_EX_STYLE {
    if is_preview() && !is_unseen() { WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE } else { WINDOW_EX_STYLE(0) }
}

/// Moves the keyboard focus, except in a preview.
pub fn focus(control: HWND) {
    if !is_preview() || is_unseen() {
        unsafe {
            let _ = SetFocus(Some(control));
        }
    }
}

/// Shows a finished form in front with the focus in `control`. A preview shows it where it is,
/// and does nothing to the foreground window or the focus.
pub fn show_form(hwnd: HWND, control: HWND) {
    LAST_FORM.with(|cell| cell.set(Some(hwnd)));
    unsafe {
        // On a desktop nobody sees there's no foreground to take, and nothing to push aside.
        if is_unseen() {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetActiveWindow(hwnd);
            let _ = SetFocus(Some(control));
            return;
        }
        if is_preview() {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            return;
        }
        let _ = ShowWindow(hwnd, SW_SHOW);
        if !SetForegroundWindow(hwnd).as_bool() {
            crate::launch::force_foreground(hwnd);
        }
        let _ = SetFocus(Some(control));
    }
}

/// Makes the window's client area exactly this size, and keeps the whole window on its screen.
pub fn fit_client(hwnd: HWND, width: i32, height: i32) {
    unsafe {
        let style = WINDOW_STYLE(GetWindowLongPtrW(hwnd, GWL_STYLE) as u32);
        let extended = WINDOW_EX_STYLE(GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32);
        let mut size = RECT { left: 0, top: 0, right: width, bottom: height };
        let _ = AdjustWindowRectEx(&mut size, style, false, extended);
        let (outer_width, outer_height) = (size.right - size.left, size.bottom - size.top);
        let mut now = RECT::default();
        let _ = GetWindowRect(hwnd, &mut now);
        let mut top = now.top;
        if !is_preview() {
            let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info).as_bool() {
                top = top.min(info.rcWork.bottom - outer_height).max(info.rcWork.top);
            }
        }
        let _ = SetWindowPos(hwnd, None, now.left, top, outer_width, outer_height, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// How far a page can scroll.
pub fn max_scroll(content: i32, view: i32) -> i32 {
    (content - view).max(0)
}

pub fn clamp_scroll(scroll: i32, content: i32, view: i32) -> i32 {
    scroll.clamp(0, max_scroll(content, view))
}

/// The scroll position that shows `top..bottom`, moving as little as possible. Something taller
/// than the view shows its top.
pub fn reveal_scroll(scroll: i32, top: i32, bottom: i32, content: i32, view: i32, margin: i32) -> i32 {
    let (want_top, want_bottom) = (top - margin, bottom + margin);
    let wanted = if want_top < scroll || want_bottom - want_top >= view {
        want_top
    } else if want_bottom > scroll + view {
        want_bottom - view
    } else {
        scroll
    };
    clamp_scroll(wanted, content, view)
}

/// The scroll thumb's top and height within a track as tall as the view. `None` when the page fits.
pub fn thumb_geometry(scroll: i32, content: i32, view: i32, inset: i32, min_height: i32) -> Option<(i32, i32)> {
    let most = max_scroll(content, view);
    if most == 0 {
        return None;
    }
    let track = view - inset * 2;
    let height = ((track as i64 * view as i64 / content as i64) as i32).max(min_height).min(track);
    let travel = track - height;
    let top = inset + (travel as i64 * scroll.clamp(0, most) as i64 / most as i64) as i32;
    Some((top, height))
}

/// The opposite of `thumb_geometry`: the scroll position for a thumb dragged to `thumb_top`.
pub fn scroll_for_thumb(thumb_top: i32, content: i32, view: i32, inset: i32, min_height: i32) -> i32 {
    let most = max_scroll(content, view);
    let Some((_, height)) = thumb_geometry(0, content, view, inset, min_height) else { return 0 };
    let travel = view - inset * 2 - height;
    if travel <= 0 {
        return 0;
    }
    let along = (thumb_top - inset).clamp(0, travel) as i64;
    ((along * most as i64 + travel as i64 / 2) / travel as i64) as i32
}

pub use crate::motion::glide_step;

/// Shows some of a window's controls and hides others, all at once. Each is a control and
/// whether it should show. One at a time, every change makes Windows work out again what each
/// of the others covers; together, it does that once.
///
/// A control hidden this way keeps the keyboard if it had it, where `ShowWindow` would have
/// taken it away. Whoever hides one that might have it sees to that.
pub fn show_together(changes: &[(HWND, bool)]) {
    use windows::Win32::UI::WindowsAndMessaging::{BeginDeferWindowPos, DeferWindowPos, EndDeferWindowPos, SWP_HIDEWINDOW, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW};
    if changes.is_empty() {
        return;
    }
    unsafe {
        let mut batch = BeginDeferWindowPos(changes.len() as i32).ok();
        for (control, show) in changes {
            let Some(open) = batch else { break };
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | if *show { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
            batch = DeferWindowPos(open, *control, None, 0, 0, 0, 0, flags).ok();
        }
        if batch.is_some_and(|open| EndDeferWindowPos(open).is_ok()) {
            return;
        }
        // Windows wouldn't take them together, as it won't for controls on different windows.
        for (control, show) in changes {
            let _ = ShowWindow(*control, if *show { SW_SHOW } else { SW_HIDE });
        }
    }
}

/// Pixels to move for a wheel turn. A notch is 120, and Windows says how many lines that is.
/// What a fine-grained wheel's small step moves short of a whole pixel is kept in `rest`, in
/// 120ths of a pixel, for the next, so slow strokes still add up.
pub fn wheel_pixels(delta: i32, lines_per_notch: i32, line_height: i32, rest: &mut i32) -> i32 {
    let exact = delta * lines_per_notch.max(0) * line_height + *rest;
    let pixels = exact / 120;
    *rest = exact - pixels * 120;
    pixels
}

/// What a notch of the wheel scrolls, as a count of lines and a line's height in pixels, from
/// how many lines Windows says a notch is, in a view this tall. `None` when Windows says a notch
/// scrolls nothing. Never more than as much as shows, less a line to keep the place by: a huge
/// count is how Windows asks for a screen at a time, and many lines in a short window come to
/// the same thing.
pub fn wheel_notch(lines: u32, line_height: i32, view_height: i32) -> Option<(i32, i32)> {
    let screen = (view_height - line_height).max(line_height);
    match lines {
        0 => None,
        lines if (lines as i64) * (line_height as i64) < screen as i64 => Some((lines as i32, line_height)),
        _ => Some((1, screen)),
    }
}

/// The word a double click picks, as a start and an end: the run of word characters, of spaces or
/// of punctuation that `at` is before, or at the end of a line the one it's after. Never takes in a
/// line break. Counted in UTF-16 units, as an edit control does.
pub fn word_around(units: &[u16], at: usize) -> (usize, usize) {
    const CR: u16 = 13;
    const LF: u16 = 10;
    // 0 is a line break, which is never picked.
    let kind = |unit: u16| -> u8 {
        if unit == CR || unit == LF {
            0
        } else if char::from_u32(unit as u32).is_some_and(char::is_whitespace) {
            1
        } else if char::from_u32(unit as u32).is_none_or(|c| c.is_alphanumeric() || c == '_') {
            // Half of a surrogate pair can't be looked up. Treating it as a letter keeps pairs whole.
            2
        } else {
            3
        }
    };
    let at = at.min(units.len());
    let on = match units.get(at) {
        Some(&unit) if kind(unit) != 0 => at,
        _ if at > 0 && kind(units[at - 1]) != 0 => at - 1,
        _ => return (at, at),
    };
    let wanted = kind(units[on]);
    let mut start = on;
    while start > 0 && kind(units[start - 1]) == wanted {
        start -= 1;
    }
    let mut end = on + 1;
    while end < units.len() && kind(units[end]) == wanted {
        end += 1;
    }
    (start, end)
}

/// Where Ctrl+Backspace deletes back to: one line break, or else any spaces and then one run of
/// word characters or of punctuation. Counted in UTF-16 units, as an edit control does.
pub fn word_start(units: &[u16], caret: usize) -> usize {
    const CR: u16 = 13;
    const LF: u16 = 10;
    let is_blank = |unit: u16| unit != CR && unit != LF && char::from_u32(unit as u32).is_some_and(char::is_whitespace);
    let is_word = |unit: u16| {
        // Half of a surrogate pair can't be looked up. Treating it as a letter keeps pairs whole.
        char::from_u32(unit as u32).is_none_or(|c| c.is_alphanumeric() || c == '_')
    };
    let mut at = caret.min(units.len());
    if at == 0 {
        return 0;
    }
    if units[at - 1] == LF {
        at -= 1;
        if at > 0 && units[at - 1] == CR {
            at -= 1;
        }
        return at;
    }
    if units[at - 1] == CR {
        return at - 1;
    }
    while at > 0 && is_blank(units[at - 1]) {
        at -= 1;
    }
    if at == 0 || units[at - 1] == CR || units[at - 1] == LF {
        return at;
    }
    let wordy = is_word(units[at - 1]);
    while at > 0 && !is_blank(units[at - 1]) && units[at - 1] != CR && units[at - 1] != LF && is_word(units[at - 1]) == wordy {
        at -= 1;
    }
    at
}

const EM_GETSEL_MSG: u32 = 0xB0;
const EM_SETSEL_MSG: u32 = 0xB1;
const EM_REPLACESEL_MSG: u32 = 0xC2;
const EDIT_KEYS_SUBCLASS: usize = 7;

thread_local! {
    /// The text box the pointer is over, by handle, or 0.
    static FIELD_HOVER: Cell<isize> = const { Cell::new(0) };
}

const FIELD_PARENT_SUBCLASS: usize = 0x4F52_4650;

/// Makes `field` the one pointed at, or none, repainting whichever changed.
fn set_field_hover(field: Option<HWND>) {
    let new = field.map_or(0, |field| field.0 as isize);
    let old = FIELD_HOVER.with(|cell| cell.replace(new));
    if old != new {
        for changed in [old, new] {
            if changed != 0 {
                motion::repaint(HWND(changed as *mut _));
            }
        }
    }
}

/// The text box whose field, as drawn on `parent`, is under `point` in its coordinates.
fn field_under(parent: HWND, point: POINT) -> Option<HWND> {
    motion::painted_by(parent, MOTION_HOVER).into_iter().find_map(|(field, rect)| {
        let inside = point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom;
        (inside && unsafe { IsWindowVisible(field).as_bool() && IsWindowEnabled(field).as_bool() }).then_some(field)
    })
}

/// The text box whose field, as drawn on `parent`, is at this place on the screen.
pub fn field_at(parent: HWND, mut on_screen: POINT) -> Option<HWND> {
    unsafe {
        let _ = windows::Win32::Graphics::Gdi::ScreenToClient(parent, &mut on_screen);
    }
    field_under(parent, on_screen)
}

/// Whether the pointer is over `hwnd` itself, or over one of `others`, rather than over
/// something on top of it or outside it, such as the part of a page scrolled out of view.
fn pointer_over(hwnd: HWND, others: &[HWND]) -> bool {
    let mut point = POINT::default();
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut point);
        let under = windows::Win32::UI::WindowsAndMessaging::WindowFromPoint(point);
        under == hwnd || others.contains(&under)
    }
}

/// Where the pointer is, in `hwnd`'s coordinates.
fn cursor_in(hwnd: HWND) -> POINT {
    let mut point = POINT::default();
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut point);
        let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut point);
    }
    point
}

fn track_leave(hwnd: HWND) {
    let mut track = windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT>() as u32,
        dwFlags: windows::Win32::UI::Input::KeyboardAndMouse::TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    unsafe {
        let _ = windows::Win32::UI::Input::KeyboardAndMouse::TrackMouseEvent(&mut track);
    }
}

/// On the window a text box sits on: the pointer is over the box's field in the margin around
/// the box itself too, such as on a search box's magnifying glass or keys.
unsafe extern "system" fn field_parent_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, _data: usize) -> LRESULT {
    unsafe {
        match message {
            WM_MOUSEMOVE => {
                let point = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
                match field_under(hwnd, point) {
                    Some(field) => {
                        set_field_hover(Some(field));
                        track_leave(hwnd);
                    }
                    None => {
                        let current = HWND(FIELD_HOVER.with(|cell| cell.get()) as *mut _);
                        if !current.is_invalid() && GetParent(current).ok() == Some(hwnd) {
                            set_field_hover(None);
                        }
                    }
                }
            }
            // A click on the field round a box, such as a search box's magnifying glass or keys,
            // goes into the box, ready to type at the end.
            WM_LBUTTONDOWN => {
                let point = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
                if let Some(field) = field_under(hwnd, point) {
                    focus(field);
                    let end = windows::Win32::UI::WindowsAndMessaging::GetWindowTextLengthW(field).max(0) as usize;
                    SendMessageW(field, windows::Win32::UI::Controls::EM_SETSEL, Some(WPARAM(end)), Some(LPARAM(end as isize)));
                    return LRESULT(0);
                }
            }
            // WM_MOUSELEAVE: into a text box, it's still over that box's field.
            0x02A3 => {
                let current = HWND(FIELD_HOVER.with(|cell| cell.get()) as *mut _);
                let still = field_under(hwnd, cursor_in(hwnd)) == Some(current) && pointer_over(hwnd, &[current]);
                if !current.is_invalid() && GetParent(current).ok() == Some(hwnd) && !still {
                    set_field_hover(None);
                }
            }
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(hwnd, Some(field_parent_proc), FIELD_PARENT_SUBCLASS);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}
const LIST_WHEEL_SUBCLASS: usize = 8;

/// Puts text where the caret is, replacing any selection, in a way Undo can take back.
pub fn replace_selection(edit: HWND, text: &str) {
    let value = wide(text);
    unsafe {
        SendMessageW(edit, EM_REPLACESEL_MSG, Some(WPARAM(1)), Some(LPARAM(value.as_ptr() as isize)));
    }
}

fn delete_word_before_caret(edit: HWND) {
    let (mut start, mut end) = (0u32, 0u32);
    unsafe {
        SendMessageW(edit, EM_GETSEL_MSG, Some(WPARAM(&mut start as *mut u32 as usize)), Some(LPARAM(&mut end as *mut u32 as isize)));
    }
    if start == end {
        let units: Vec<u16> = get_text(edit).encode_utf16().collect();
        let from = word_start(&units, end as usize);
        if from == end as usize {
            return;
        }
        unsafe {
            SendMessageW(edit, EM_SETSEL_MSG, Some(WPARAM(from)), Some(LPARAM(end as isize)));
        }
    }
    replace_selection(edit, "");
}

/// True if a multi-line box has more lines than it can show.
fn edit_overflows(edit: HWND) -> bool {
    unsafe {
        let style = GetWindowLongPtrW(edit, GWL_STYLE) as u32;
        style & ES_MULTILINE as u32 != 0 && edit_needs_bar(edit)
    }
}

/// Everything plain Win32 text boxes miss: Ctrl+Backspace and Ctrl+A, without the odd characters
/// they would otherwise type. A wheel turn they can't use goes on to the page behind them.
unsafe extern "system" fn edit_keys_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, _data: usize) -> LRESULT {
    unsafe {
        match message {
            WM_CHAR if matches!(wparam.0, 0x7F | 0x01) => return LRESULT(0),
            WM_KEYDOWN if GetKeyState(VK_CONTROL.0 as i32) < 0 && GetKeyState(VK_MENU.0 as i32) >= 0 => {
                if wparam.0 == VK_BACK.0 as usize {
                    delete_word_before_caret(hwnd);
                    return LRESULT(0);
                }
                if wparam.0 == 'A' as usize {
                    SendMessageW(hwnd, EM_SETSEL_MSG, Some(WPARAM(0)), Some(LPARAM(-1)));
                    return LRESULT(0);
                }
            }
            WM_MOUSEWHEEL if !edit_overflows(hwnd) => {
                if let Ok(parent) = GetParent(hwnd) {
                    return SendMessageW(parent, message, Some(wparam), Some(lparam));
                }
            }
            // Pointed at, its field's border comes up a little.
            WM_MOUSEMOVE => {
                if FIELD_HOVER.with(|cell| cell.get()) != hwnd.0 as isize {
                    set_field_hover(Some(hwnd));
                }
                track_leave(hwnd);
            }
            // WM_MOUSELEAVE: onto the margin of its own field, it's still pointed at.
            0x02A3 => {
                if FIELD_HOVER.with(|cell| cell.get()) == hwnd.0 as isize {
                    let parent = GetParent(hwnd).unwrap_or_default();
                    if field_under(parent, cursor_in(parent)) != Some(hwnd) || !pointer_over(parent, &[hwnd]) {
                        set_field_hover(None);
                    }
                }
            }
            WM_NCDESTROY => {
                if FIELD_HOVER.with(|cell| cell.get()) == hwnd.0 as isize {
                    FIELD_HOVER.with(|cell| cell.set(0));
                }
                motion::forget(hwnd);
                let _ = RemoveWindowSubclass(hwnd, Some(edit_keys_proc), EDIT_KEYS_SUBCLASS);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}

/// A list with nothing to scroll passes the wheel on to the page behind it.
unsafe extern "system" fn list_wheel_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, _data: usize) -> LRESULT {
    unsafe {
        match message {
            WM_MOUSEWHEEL if !list_overflows(hwnd) => {
                if let Ok(parent) = GetParent(hwnd) {
                    return SendMessageW(parent, message, Some(wparam), Some(lparam));
                }
            }
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(hwnd, Some(list_wheel_proc), LIST_WHEEL_SUBCLASS);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}

pub fn list_overflows(list: HWND) -> bool {
    unsafe {
        let count = SendMessageW(list, LB_GETCOUNT, None, None).0.max(0) as i32;
        let height = SendMessageW(list, LB_GETITEMHEIGHT, None, None).0.max(0) as i32;
        let mut client = RECT::default();
        let _ = GetClientRect(list, &mut client);
        count * height > client.bottom
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    Normal = 1,
    Primary = 2,
    Danger = 3,
    Switch = 4,
}

impl ButtonKind {
    fn from_data(value: isize) -> Option<ButtonKind> {
        match value {
            1 => Some(ButtonKind::Normal),
            2 => Some(ButtonKind::Primary),
            3 => Some(ButtonKind::Danger),
            4 => Some(ButtonKind::Switch),
            _ => None,
        }
    }
}

/// Fonts, brushes and painting shared by a form's controls. Owned by its window.
pub struct Style {
    pub theme: Theme,
    pub dpi: u32,
    pub font: HFONT,
    pub bold: HFONT,
    pub title: HFONT,
    pub small: HFONT,
    /// Sentences that explain something. Small text is for labels, and tiring to read at length.
    pub note: HFONT,
    pub icon: HFONT,
    pub icon_small: HFONT,
    /// The symbol on a page's badge.
    pub badge: HFONT,
    field: HBRUSH,
    card: HBRUSH,
    pub side: HBRUSH,
    /// Behind controls in a boxed group.
    boxed: HBRUSH,
    /// Text boxes whose rounded field the parent paints.
    fields: Vec<HWND>,
    /// The ones of those with a magnifying glass.
    search_fields: Vec<HWND>,
    cards: Vec<Card>,
    /// Focus rings show only once the keyboard has moved focus, not after a click.
    pub focus_by_keyboard: bool,
    /// Text and text boxes saying something's wrong.
    alerts: Vec<HWND>,
    /// Text about something that's off. A disabled static control draws itself embossed, so this
    /// only changes its colour.
    dimmed: Vec<HWND>,
    /// A line under a switch's name, saying what it does, drawn by the switch itself.
    switch_notes: Vec<(HWND, String)>,
    /// The window whose controls sit on the side rail, and the rail's colour.
    rail: Option<(HWND, crate::gfx::Rgb, HBRUSH)>,
    /// Coloured squares with a symbol, beside a page's title.
    badges: Vec<Badge>,
    /// A row outlined for a moment, because a search just went to it: the window it's on, and
    /// where, in that window's coordinates.
    pub flash: Option<(HWND, RECT)>,
    /// Where the last outline was, so it can fade away there once it's taken off.
    flash_last: Cell<Option<(HWND, RECT)>>,
    /// The Settings window's look: groups are rows split by hairlines rather than raised cards,
    /// buttons are outlined, drop-downs show only their value until pointed at, and type is a
    /// size smaller. Other forms keep the raised look.
    pub quiet: bool,
    /// A picture drawn at the left of a boxed row, such as Orbit's own icon by its version.
    pictures: Vec<Picture>,
    /// Keys shown as caps at the right of an empty text box, saying how to get to it, and the
    /// room kept for them.
    key_hints: Vec<(HWND, String, i32)>,
}

/// Premultiplied pixels, `rect.right - rect.left` square, painted while `anchor` shows.
struct Picture {
    rect: RECT,
    anchor: HWND,
    parent: HWND,
    pixels: Vec<u8>,
}

/// A page's coloured square, painted by the window behind it while `anchor` shows.
struct Badge {
    rect: RECT,
    anchor: HWND,
    parent: HWND,
    color: crate::gfx::Rgb,
    glyph: char,
}

/// How much of a tile's square a symbol takes in the icon styles that fill their place.
pub const FILLING_SHARE: f32 = 0.84;

/// A page's symbol, `size` across, at `x`, `y`, in the icon style chosen in Settings and in the
/// page's colour where the style has one. In high contrast it's the background colour on a square
/// of the text colour, so nothing depends on a colour Windows didn't choose.
pub fn draw_badge(buffer: &mut Backbuffer, theme: &Theme, font: HFONT, x: i32, y: i32, size: i32, color: crate::gfx::Rgb, glyph: char) {
    use orbit_core::settings::IconStyle;
    let radius = (size as f32 * 0.26).max(3.0);
    let area = RECT { left: x, top: y, right: x + size, bottom: y + size };
    let symbol = (size as f32 * 0.6).round() as i32;
    if theme.high_contrast {
        buffer.fill_round_rect(x, y, size, size, radius, theme.text);
        buffer.symbol_centered(&glyph.to_string(), font, symbol, false, theme.background, area);
        return;
    }
    let dark = theme.background.0 < 128;
    let colours = (color.mix(crate::gfx::Rgb(255, 255, 255), 0.2), color.mix(crate::gfx::Rgb(0, 0, 0), 0.18));
    // The styles that fill their place take most of the square a tile would.
    if crate::ui::draw_filling_symbol(buffer, theme, glyph, colours, false, false, (size as f32 * FILLING_SHARE).round(), area) {
        return;
    }
    let (heavy, ink) = match crate::rows::icon_style() {
        IconStyle::Plain | IconStyle::Grey | IconStyle::Amber => (false, theme.secondary),
        IconStyle::Coloured | IconStyle::Solid => (false, crate::rows::coloured_symbol(colours, dark)),
        IconStyle::GreyTiles => {
            buffer.fill_round_rect(x, y, size, size, radius, theme.keycap);
            (false, theme.text)
        }
        IconStyle::TintedTiles => {
            let (fill, alpha, ink) = crate::rows::tinted_tile(colours, dark);
            buffer.fill_round_rect_alpha(x, y, size, size, radius, fill, alpha);
            (true, ink)
        }
    };
    buffer.symbol_centered(&glyph.to_string(), font, symbol, heavy, ink, area);
}

/// A rounded group of controls, painted by the window behind them. It shows while `anchor` does,
/// which is how it follows its page.
struct Card {
    rect: RECT,
    anchor: HWND,
    /// The window it's painted on. `rect` is in this window's coordinates.
    parent: HWND,
    /// Lines between rows, as y positions.
    lines: Vec<i32>,
    /// In the quiet look, a group that keeps a box around it.
    boxed: bool,
}

/// The rounded box around a boxed group in the quiet look.
const RADIUS_BOX: i32 = 10;
/// Room inside a boxed group.
const BOX_PAD_DIP: i32 = 14;

impl Style {
    pub fn new(theme: Theme, dpi: u32) -> Style {
        Style::with_look(theme, dpi, false)
    }

    /// The Settings window's quieter look. See `quiet`.
    pub fn new_quiet(theme: Theme, dpi: u32) -> Style {
        Style::with_look(theme, dpi, true)
    }

    fn with_look(theme: Theme, dpi: u32, quiet: bool) -> Style {
        let px = |value: i32| scale(value, dpi);
        // Body, title, labels and notes.
        let (body, title, small, note) = if quiet { (13, 21, 11, 12) } else { (14, 22, 12, 13) };
        let create_font = if quiet { create_font_smooth } else { create_font };
        unsafe {
            Style {
                theme,
                dpi,
                font: create_font(crate::gfx::ui_face(), px(body), FW_NORMAL.0 as i32),
                bold: create_font(crate::gfx::ui_face(), px(body), FW_SEMIBOLD.0 as i32),
                title: create_font(crate::gfx::ui_face(), px(title), FW_SEMIBOLD.0 as i32),
                small: create_font(crate::gfx::ui_face(), px(small), FW_NORMAL.0 as i32),
                note: create_font(crate::gfx::ui_face(), px(note), FW_NORMAL.0 as i32),
                icon: create_icon_font(px(16)),
                icon_small: create_icon_font(px(11)),
                badge: create_icon_font(px(20)),
                field: CreateSolidBrush(theme.field.colorref()),
                card: CreateSolidBrush(theme.card.colorref()),
                side: CreateSolidBrush(theme.sidebar.colorref()),
                boxed: CreateSolidBrush(theme.card.mix(theme.text, if theme.high_contrast { 0.0 } else if theme.background.0 < 128 { 0.025 } else { 0.018 }).colorref()),
                fields: Vec::new(),
                search_fields: Vec::new(),
                cards: Vec::new(),
                focus_by_keyboard: true,
                alerts: Vec::new(),
                dimmed: Vec::new(),
                switch_notes: Vec::new(),
                rail: None,
                badges: Vec::new(),
                flash: None,
                flash_last: Cell::new(None),
                quiet,
                pictures: Vec::new(),
                key_hints: Vec::new(),
            }
        }
    }

    /// Room between a group's edge and what's in it, across.
    fn card_pad(&self) -> i32 {
        if self.quiet { 0 } else { self.px(CARD_PAD_DIP) }
    }

    /// The corner of a field, a drop-down or a button.
    pub fn field_radius(&self) -> i32 {
        self.px(if self.quiet { 7 } else { RADIUS_FIELD })
    }

    /// A hairline a step lighter than the lines between rows, around fields and buttons.
    /// Takes the outline a search left away at once, as when another page replaces its row.
    pub fn drop_flash(&mut self) {
        self.flash = None;
        if let Some((hwnd, _)) = self.flash_last.take() {
            motion::settle(hwnd, MOTION_FLASH, 0.0);
        }
    }

    pub fn outline(&self) -> crate::gfx::Rgb {
        if self.theme.high_contrast { self.theme.text } else { self.theme.divider.mix(self.theme.text, if self.is_dark() { 0.07 } else { 0.06 }) }
    }

    /// The row of a showing card on `parent` that `y` is in: from the line above it, or the
    /// card's top, to the line below it, or the card's bottom.
    pub fn row_around(&self, parent: HWND, y: i32) -> Option<RECT> {
        let card = self.cards.iter().find(|card| {
            card.parent == parent && card.rect.top <= y && y < card.rect.bottom && unsafe { IsWindowVisible(card.anchor) }.as_bool()
        })?;
        let top = card.lines.iter().copied().filter(|line| *line <= y).max().unwrap_or(card.rect.top);
        let bottom = card.lines.iter().copied().filter(|line| *line > y).min().unwrap_or(card.rect.bottom);
        Some(RECT { left: card.rect.left, top, right: card.rect.right, bottom })
    }

    /// Controls on this window sit on a rail of this colour, rather than the page's.
    pub fn set_rail(&mut self, parent: HWND, color: crate::gfx::Rgb) {
        unsafe {
            if let Some((_, _, old)) = self.rail.take() {
                let _ = DeleteObject(old.into());
            }
            self.rail = Some((parent, color, CreateSolidBrush(color.colorref())));
        }
    }

    pub fn rail_brush(&self) -> Option<HBRUSH> {
        self.rail.map(|rail| rail.2)
    }

    pub fn is_alert(&self, control: HWND) -> bool {
        self.alerts.contains(&control)
    }

    /// Shows this text as being about something that's off.
    pub fn set_dimmed(&mut self, control: HWND, on: bool) {
        self.dimmed.retain(|existing| *existing != control);
        if on {
            self.dimmed.push(control);
        }
    }

    /// Shows this text, or the border of this box, as a problem.
    pub fn set_alert(&mut self, control: HWND, on: bool) {
        self.alerts.retain(|existing| *existing != control);
        if on {
            self.alerts.push(control);
        }
    }

    /// Something on a page got `delta` taller at `y`: the card around it grows, and what's below
    /// moves down. `page` is that page's controls, because pages share a window and coordinates.
    pub fn shift_cards(&mut self, page: &[HWND], y: i32, delta: i32) {
        for badge in &mut self.badges {
            if page.contains(&badge.anchor) && badge.rect.top >= y {
                badge.rect.top += delta;
                badge.rect.bottom += delta;
            }
        }
        for card in &mut self.cards {
            if !page.contains(&card.anchor) {
                continue;
            }
            if card.rect.top >= y {
                card.rect.top += delta;
                card.rect.bottom += delta;
            } else if card.rect.bottom >= y {
                card.rect.bottom += delta;
            } else {
                continue;
            }
            for line in &mut card.lines {
                if *line >= y {
                    *line += delta;
                }
            }
        }
    }

    pub fn is_dark(&self) -> bool {
        self.theme.background.0 < 128
    }

    pub fn px(&self, value: i32) -> i32 {
        scale(value, self.dpi)
    }

    fn field_rect(&self, control: HWND) -> RECT {
        let mut rect = RECT::default();
        unsafe {
            let parent = GetParent(control).unwrap_or_default();
            let _ = GetWindowRect(control, &mut rect);
            let mut origin = POINT { x: rect.left, y: rect.top };
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(parent, &mut origin);
            let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
            let (pad_x, pad_y) = (self.px(8), self.px(4));
            let glass = if self.search_fields.contains(&control) { self.px(SEARCH_GLASS_DIP) } else { 0 };
            let hint = self.key_hints.iter().find(|hint| hint.0 == control).map_or(0, |hint| hint.2);
            RECT { left: origin.x - pad_x - glass, top: origin.y - pad_y, right: origin.x + width + pad_x + hint, bottom: origin.y + height + pad_y }
        }
    }

    /// True if this control sits on a card that's showing.
    fn on_card(&self, control: HWND) -> bool {
        self.card_of(control).is_some()
    }

    /// The showing card this control sits on.
    fn card_of(&self, control: HWND) -> Option<&Card> {
        unsafe {
            let Ok(parent) = GetParent(control) else { return None };
            let mut rect = RECT::default();
            let _ = GetWindowRect(control, &mut rect);
            let mut middle = POINT { x: (rect.left + rect.right) / 2, y: (rect.top + rect.bottom) / 2 };
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(parent, &mut middle);
            self.cards.iter().find(|card| {
                // A window's own coordinates mean nothing on another window's card.
                card.parent == parent
                    && IsWindowVisible(card.anchor).as_bool()
                    && middle.x >= card.rect.left
                    && middle.x < card.rect.right
                    && middle.y >= card.rect.top
                    && middle.y < card.rect.bottom
            })
        }
    }

    fn surface_of(&self, control: HWND) -> (crate::gfx::Rgb, HBRUSH) {
        if let Some((parent, color, brush)) = self.rail {
            if unsafe { GetParent(control) }.ok() == Some(parent) {
                return (color, brush);
            }
        }
        match self.card_of(control) {
            Some(card) if card.boxed => (self.box_fill(), self.boxed),
            Some(_) => (self.theme.card, self.card),
            None => (self.theme.sidebar, self.side),
        }
    }

    /// Inside a boxed group: a touch off the page.
    pub fn box_fill(&self) -> crate::gfx::Rgb {
        if self.theme.high_contrast { self.theme.card } else { self.theme.card.mix(self.theme.text, if self.is_dark() { 0.025 } else { 0.018 }) }
    }

    /// Paints the window: `decorate` first, then the fields. Children draw themselves on top.
    pub fn paint(&self, hwnd: HWND, decorate: impl FnOnce(&mut Backbuffer)) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut client = RECT::default();
            let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut client);
            // Only the part that needs drawing is drawn and copied, which is what keeps a frame
            // of a long page scrolling as cheap as the strip it uncovers. The picture is as big
            // as the window all the same, so everything stays where it is, but Windows only
            // finds memory for the rows that are touched.
            let dirty = RECT { left: ps.rcPaint.left.max(0), top: ps.rcPaint.top.max(0), right: ps.rcPaint.right.min(client.right), bottom: ps.rcPaint.bottom.min(client.bottom) };
            let shows = |rect: &RECT| rect.left < dirty.right && rect.right > dirty.left && rect.top < dirty.bottom && rect.bottom > dirty.top;
            if dirty.right > dirty.left
                && dirty.bottom > dirty.top
                && let Some(mut buffer) = Backbuffer::new(client.right, client.bottom)
            {
                buffer.fill_rect(dirty.left, dirty.top, dirty.right - dirty.left, dirty.bottom - dirty.top, self.theme.sidebar);
                decorate(&mut buffer);
                for card in &self.cards {
                    if card.parent != hwnd || !shows(&card.rect) || !IsWindowVisible(card.anchor).as_bool() {
                        continue;
                    }
                    let (width, height) = (card.rect.right - card.rect.left, card.rect.bottom - card.rect.top);
                    let inset = 1.max(self.dpi as i32 / 96);
                    if self.quiet && card.boxed {
                        let radius = self.px(RADIUS_BOX) as f32;
                        buffer.fill_round_rect(card.rect.left, card.rect.top, width, height, radius, self.theme.divider);
                        buffer.fill_round_rect(card.rect.left + inset, card.rect.top + inset, width - inset * 2, height - inset * 2, radius - inset as f32, self.box_fill());
                        continue;
                    }
                    if self.quiet {
                        // A line over the group, under its heading, and a line between rows.
                        buffer.fill_rect(card.rect.left, card.rect.top, width, inset, self.theme.divider);
                        for line in &card.lines {
                            buffer.fill_rect(card.rect.left, *line, width, inset, self.theme.divider);
                        }
                        continue;
                    }
                    let radius = self.px(RADIUS_CARD) as f32;
                    buffer.fill_round_rect(card.rect.left, card.rect.top, width, height, radius, self.theme.divider);
                    buffer.fill_round_rect(card.rect.left + inset, card.rect.top + inset, width - inset * 2, height - inset * 2, radius - inset as f32, self.theme.card);
                    let pad = self.card_pad();
                    for line in &card.lines {
                        buffer.fill_rect(card.rect.left + pad, *line, width - pad * 2, inset, self.theme.divider);
                    }
                }
                // In the space between a row's edge and its controls, so they don't cover it.
                // It fades in where the search went, and away again when it's done.
                if let Some(flash) = self.flash {
                    // A new outline fades in from nothing.
                    if self.flash_last.get() != Some(flash) {
                        motion::settle(flash.0, MOTION_FLASH, 0.0);
                    }
                    self.flash_last.set(Some(flash));
                }
                if let Some((parent, rect)) = self.flash_last.get()
                    && parent == hwnd
                    && shows(&rect)
                {
                    let shown = motion::follow_in(hwnd, MOTION_FLASH, if self.flash.is_some() { 1.0 } else { 0.0 }, motion::FADE, hwnd, rect);
                    if shown > 0.0 {
                        let (inset, thickness) = (self.px(2), self.px(2).max(2));
                        let (width, height) = (rect.right - rect.left - inset * 2, rect.bottom - rect.top - inset * 2);
                        let color = if self.theme.high_contrast { self.theme.text } else { self.theme.accent };
                        let alpha = (shown * 255.0).round() as u8;
                        buffer.stroke_round_rect_alpha(rect.left + inset, rect.top + inset, width, height, self.px(RADIUS_CARD - 3) as f32, thickness as f32, color, alpha);
                    }
                }
                for picture in &self.pictures {
                    if picture.parent != hwnd || !shows(&picture.rect) || !IsWindowVisible(picture.anchor).as_bool() {
                        continue;
                    }
                    buffer.blit_premultiplied(picture.rect.left, picture.rect.top, picture.rect.right - picture.rect.left, &picture.pixels);
                }
                for badge in &self.badges {
                    if badge.parent != hwnd || !shows(&badge.rect) || !IsWindowVisible(badge.anchor).as_bool() {
                        continue;
                    }
                    draw_badge(&mut buffer, &self.theme, self.badge, badge.rect.left, badge.rect.top, badge.rect.right - badge.rect.left, badge.color, badge.glyph);
                }
                let focus = GetFocus();
                let pointed_at = FIELD_HOVER.with(|cell| cell.get());
                for control in &self.fields {
                    if GetParent(*control).ok() != Some(hwnd) || !IsWindowVisible(*control).as_bool() {
                        continue;
                    }
                    let rect = self.field_rect(*control);
                    if !shows(&rect) {
                        continue;
                    }
                    let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
                    let radius = self.field_radius() as f32;
                    // The border comes up a little when pointed at, and turns the accent colour
                    // with the focus, fading between them rather than snapping.
                    let lit = pointed_at == control.0 as isize && IsWindowEnabled(*control).as_bool();
                    let lit = motion::follow_in(*control, MOTION_HOVER, if lit { 1.0 } else { 0.0 }, motion::HOVER, hwnd, rect);
                    let lift = motion::follow_in(*control, MOTION_FOCUS, if focus == *control { 1.0 } else { 0.0 }, motion::HOVER, hwnd, rect);
                    let rest = if self.quiet { self.outline() } else { self.theme.divider };
                    let pointed = rest.mix(self.theme.text, if self.is_dark() { 0.2 } else { 0.16 });
                    let border = if self.alerts.contains(control) { self.theme.danger } else { rest.mix(pointed, lit).mix(self.theme.accent, lift) };
                    buffer.fill_round_rect(rect.left, rect.top, width, height, radius, border);
                    let inset = 1.max(self.dpi as i32 / 96);
                    buffer.fill_round_rect(rect.left + inset, rect.top + inset, width - inset * 2, height - inset * 2, radius - inset as f32, self.theme.field);
                    if self.search_fields.contains(control) {
                        let glass = RECT { left: rect.left + self.px(4), top: rect.top, right: rect.left + self.px(8 + SEARCH_GLASS_DIP), bottom: rect.bottom };
                        buffer.symbol_centered("\u{E721}", self.icon_small, self.px(12), false, self.theme.secondary, glass);
                    }
                    // Its keys fade out as it takes the focus, and back when it lets go.
                    if let Some((_, keys, _)) = self.key_hints.iter().find(|hint| hint.0 == *control)
                        && lift < 1.0
                        && GetWindowTextLengthW(*control) == 0
                    {
                        let caps = crate::ui::keycaps_width(&buffer, keys, self.small, self.icon_small, self.dpi);
                        let fill = self.theme.field.mix(self.theme.text, if self.is_dark() { 0.07 } else { 0.05 }).mix(self.theme.field, lift);
                        let ink = self.theme.tertiary.mix(self.theme.field, lift);
                        crate::ui::draw_keycaps(&mut buffer, keys, rect.right - self.px(6) - caps, (rect.top + rect.bottom) / 2, self.small, self.icon_small, (fill, 255), ink, self.dpi);
                    }
                }
                buffer.copy_area_to_dc(dc, dirty);
            }
            let _ = EndPaint(hwnd, &ps);
        }
    }

    /// The colour and drawing messages every form treats the same way. `None` means not handled.
    pub fn handle(&self, _hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        unsafe {
            match message {
                WM_ERASEBKGND => Some(LRESULT(1)),
                WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
                    let dc = HDC(wparam.0 as *mut _);
                    let control = HWND(lparam.0 as *mut _);
                    let id = GetDlgCtrlID(control);
                    let color = if self.alerts.contains(&control) {
                        self.theme.danger
                    } else if self.dimmed.contains(&control) || !IsWindowEnabled(control).as_bool() {
                        self.theme.tertiary
                    } else {
                        match id {
                            ID_NOTE => self.theme.secondary,
                            ID_STATUS_TEXT => self.theme.accent,
                            _ => self.theme.text,
                        }
                    };
                    // A text box that's turned off asks here, but it still sits on its field.
                    if self.fields.contains(&control) {
                        SetTextColor(dc, color.colorref());
                        SetBkColor(dc, self.theme.field.colorref());
                        return Some(LRESULT(self.field.0 as isize));
                    }
                    let (surface, brush) = self.surface_of(control);
                    SetTextColor(dc, color.colorref());
                    SetBkColor(dc, surface.colorref());
                    Some(LRESULT(brush.0 as isize))
                }
                WM_CTLCOLOREDIT => {
                    let dc = HDC(wparam.0 as *mut _);
                    SetTextColor(dc, self.theme.text.colorref());
                    SetBkColor(dc, self.theme.field.colorref());
                    Some(LRESULT(self.field.0 as isize))
                }
                WM_CTLCOLORLISTBOX => {
                    // The list of an open drop-down isn't on a card, and looks like a text box.
                    let control = HWND(lparam.0 as *mut _);
                    let (surface, brush) = if self.on_card(control) { (self.theme.card, self.card) } else { (self.theme.field, self.field) };
                    let dc = HDC(wparam.0 as *mut _);
                    SetTextColor(dc, self.theme.text.colorref());
                    SetBkColor(dc, surface.colorref());
                    Some(LRESULT(brush.0 as isize))
                }
                WM_COMMAND => {
                    // A text box's border follows the keyboard focus.
                    let notification = (wparam.0 >> 16) as u32;
                    let control = HWND(lparam.0 as *mut _);
                    if (notification == EN_SETFOCUS || notification == EN_KILLFOCUS) && self.fields.contains(&control) {
                        // The field is painted by the window the box sits on.
                        let rect = self.field_rect(control);
                        let _ = InvalidateRect(GetParent(control).ok(), Some(&rect), false);
                    }
                    if notification == EN_CHANGE {
                        sync_scroll_bar(control);
                        // Its keys show only while it's empty.
                        if self.key_hints.iter().any(|hint| hint.0 == control) {
                            let rect = self.field_rect(control);
                            let _ = InvalidateRect(GetParent(control).ok(), Some(&rect), false);
                        }
                    }
                    if notification == CBN_SELCHANGE || notification == CBN_CLOSEUP || notification == CBN_DROPDOWN {
                        let _ = InvalidateRect(Some(control), None, false);
                    }
                    None
                }
                WM_DRAWITEM => {
                    let item = &*(lparam.0 as *const DRAWITEMSTRUCT);
                    if item.CtlType != ODT_COMBOBOX {
                        return None;
                    }
                    self.draw_combo_item(item);
                    Some(LRESULT(1))
                }
                WM_NOTIFY => {
                    let header = &*(lparam.0 as *const NMHDR);
                    if header.code != NM_CUSTOMDRAW {
                        return None;
                    }
                    let kind = ButtonKind::from_data(GetWindowLongPtrW(header.hwndFrom, GWLP_USERDATA))?;
                    let draw = &*(lparam.0 as *const NMCUSTOMDRAW);
                    if draw.dwDrawStage != CDDS_PREPAINT {
                        return None;
                    }
                    self.draw_button(draw, kind);
                    Some(LRESULT(CDRF_SKIPDEFAULT as isize))
                }
                _ => None,
            }
        }
    }

    fn draw_button(&self, draw: &NMCUSTOMDRAW, kind: ButtonKind) {
        let (width, height) = (draw.rc.right - draw.rc.left, draw.rc.bottom - draw.rc.top);
        let Some(mut buffer) = Backbuffer::new(width, height) else { return };
        let theme = &self.theme;
        let (surface, _) = self.surface_of(draw.hdr.hwndFrom);
        buffer.fill(surface);
        let hot = draw.uItemState.contains(CDIS_HOT);
        let pressed = draw.uItemState.contains(CDIS_SELECTED);
        let focused = draw.uItemState.contains(CDIS_FOCUS) && self.focus_by_keyboard;
        let text = get_text(draw.hdr.hwndFrom);
        let radius = self.field_radius() as f32;
        let control = draw.hdr.hwndFrom;
        if kind == ButtonKind::Switch {
            let disabled = draw.uItemState.contains(CDIS_DISABLED);
            let lit = motion::follow(control, MOTION_HOVER, if hot && !disabled { 1.0 } else { 0.0 }, motion::HOVER);
            let fill = if self.quiet { theme.selection.mix(surface, 0.45) } else { theme.selection };
            let row = surface.mix(fill, lit);
            if lit > 0.0 {
                buffer.fill_round_rect(0, 0, width, height, radius, row);
            }
            let on = is_checked(control);
            let amount = motion::follow(control, MOTION_STATE, if on { 1.0 } else { 0.0 }, motion::SLIDE);
            let (switch_width, switch_height) = self.switch_size();
            let x = width - switch_width - self.px(8);
            let y = (height - switch_height) / 2;
            let shown = motion::follow(control, MOTION_FOCUS, if focused { 1.0 } else { 0.0 }, motion::ring(focused));
            if shown > 0.0 {
                let ring = self.px(2);
                buffer.fill_round_rect(x - ring, y - ring, switch_width + ring * 2, switch_height + ring * 2, (switch_height / 2 + ring) as f32, row.mix(theme.text, shown));
                buffer.fill_round_rect(x - ring / 2, y - ring / 2, switch_width + ring, switch_height + ring, (switch_height / 2) as f32, row);
            }
            self.draw_switch_at(&mut buffer, x, y, amount, disabled, surface);
            let name_ink = if disabled { theme.tertiary } else { theme.text };
            match self.switch_notes.iter().find(|(control, _)| *control == draw.hdr.hwndFrom) {
                Some((_, note)) => {
                    let (top, name_height) = (self.px(SWITCH_PAD_DIP), self.px(20));
                    buffer.text(&text, self.font, name_ink, RECT { left: self.px(8), top, right: x - self.px(16), bottom: top + name_height }, false);
                    let ink = if disabled { theme.tertiary } else { theme.secondary };
                    buffer.text_wrapped(note, self.note, ink, RECT { left: self.px(8), top: top + name_height, right: x - self.px(16), bottom: height });
                }
                None => {
                    let rect = RECT { left: self.px(8), top: 0, right: x - self.px(10), bottom: height };
                    buffer.text(&text, self.font, name_ink, rect, false);
                }
            }
        } else {
            // Waiting for a second press, so it looks like what it's about to do.
            let (fill, ink) = match kind {
                _ if self.is_alert(draw.hdr.hwndFrom) => (theme.danger, crate::ui::ink_on(theme.danger)),
                ButtonKind::Primary => (theme.accent, theme.on_accent),
                ButtonKind::Danger => (theme.keycap, theme.danger),
                _ => (theme.keycap, theme.text),
            };
            let disabled = draw.uItemState.contains(CDIS_DISABLED);
            if self.quiet && matches!(kind, ButtonKind::Normal | ButtonKind::Danger) && !self.is_alert(draw.hdr.hwndFrom) && !theme.high_contrast {
                // Outlined, filling in a little when pointed at or pressed.
                let ink = if disabled { theme.tertiary } else { ink };
                let lit = motion::follow(control, MOTION_HOVER, if hot && !disabled { 1.0 } else { 0.0 }, motion::HOVER);
                let fill = if disabled {
                    surface
                } else if pressed {
                    theme.selection.mix(surface, 0.2)
                } else {
                    surface.mix(theme.selection.mix(surface, 0.45), lit)
                };
                let shown = motion::follow(control, MOTION_FOCUS, if focused { 1.0 } else { 0.0 }, motion::ring(focused));
                let edge = if disabled { self.outline().mix(surface, 0.4) } else { self.outline().mix(theme.text, shown) };
                let line = 1.max(self.dpi as i32 / 96);
                buffer.fill_round_rect(0, 0, width, height, radius, edge);
                buffer.fill_round_rect(line, line, width - line * 2, height - line * 2, radius - line as f32, fill);
                buffer.text_centered(&text, self.font, ink, RECT { left: 0, top: 0, right: width, bottom: height });
                buffer.copy_to_dc_at(draw.hdc, draw.rc.left, draw.rc.top);
                return;
            }
            let ink = if disabled { theme.secondary } else { ink };
            let lit = motion::follow(control, MOTION_HOVER, if hot && !disabled { 1.0 } else { 0.0 }, motion::HOVER);
            let fill = if disabled {
                fill.mix(surface, 0.5)
            } else if pressed {
                fill.mix(surface, 0.25)
            } else {
                fill.mix(fill.mix(theme.text, 0.1), lit)
            };
            let shown = motion::follow(control, MOTION_FOCUS, if focused { 1.0 } else { 0.0 }, motion::ring(focused));
            if shown > 0.0 {
                let ring = 1.max(self.dpi as i32 / 96);
                buffer.fill_round_rect(0, 0, width, height, radius, fill.mix(theme.text, shown));
                buffer.fill_round_rect(ring, ring, width - ring * 2, height - ring * 2, radius - ring as f32, fill);
            } else {
                buffer.fill_round_rect(0, 0, width, height, radius, fill);
            }
            buffer.text_centered(&text, self.font, ink, RECT { left: 0, top: 0, right: width, bottom: height });
        }
        buffer.copy_to_dc_at(draw.hdc, draw.rc.left, draw.rc.top);
    }

    /// How big a switch is: 36 by 20 DIP, or 32 by 18 in the quiet look.
    pub fn switch_size(&self) -> (i32, i32) {
        if self.quiet { (self.px(32), self.px(18)) } else { (self.px(36), self.px(20)) }
    }

    /// A switch's track and knob, with its top left at `x`, `y`.
    pub fn draw_switch(&self, buffer: &mut Backbuffer, x: i32, y: i32, on: bool, disabled: bool, surface: crate::gfx::Rgb) {
        let amount = if on { 1.0 } else { 0.0 };
        self.draw_switch_at(buffer, x, y, amount, disabled, surface);
    }

    /// A switch part way from off (0) to on (1), as it slides.
    pub fn draw_switch_at(&self, buffer: &mut Backbuffer, x: i32, y: i32, amount: f32, disabled: bool, surface: crate::gfx::Rgb) {
        let theme = &self.theme;
        let (switch_width, switch_height) = self.switch_size();
        // Off, the track is a soft step off the page rather than a dark slot.
        let off = if self.quiet && !theme.high_contrast { surface.mix(theme.text, if self.is_dark() { 0.16 } else { 0.13 }) } else { theme.keycap };
        let track = off.mix(theme.accent, amount);
        // Something that can't be changed fades most of the way into the page, on or off.
        let fade = if self.quiet { 0.7 } else { 0.55 };
        let track = if disabled { track.mix(surface, fade) } else { track };
        buffer.fill_round_rect(x, y, switch_width, switch_height, (switch_height / 2) as f32, track);
        let gap = if self.quiet { self.px(2) } else { self.px(3) };
        let knob = switch_height - gap * 2;
        let travel = (switch_width - knob - gap * 2) as f32;
        // Wherever it is on its way across, between pixels too, so it slides evenly.
        let knob_x = (x + gap) as f32 + travel * amount;
        // White reads as a switch on a light surface, where a dark knob looks heavy.
        let plain = theme.secondary.mix(theme.on_accent, amount);
        let knob_fill = if self.is_dark() || theme.high_contrast { plain } else { crate::gfx::Rgb(255, 255, 255) };
        let knob_fill = if disabled { knob_fill.mix(surface, if self.quiet { 0.6 } else { 0.45 }) } else { knob_fill };
        buffer.fill_round_rect_at(knob_x, (y + gap) as f32, knob as f32, knob as f32, knob as f32 / 2.0, knob_fill);
    }

    /// A row of an open drop-down. The closed face is painted by `combo_proc`.
    fn draw_combo_item(&self, item: &DRAWITEMSTRUCT) {
        if item.itemID == u32::MAX || item.itemState.0 & ODS_COMBOBOXEDIT.0 != 0 {
            return;
        }
        let (width, height) = (item.rcItem.right - item.rcItem.left, item.rcItem.bottom - item.rcItem.top);
        let Some(mut buffer) = Backbuffer::new(width, height) else { return };
        let theme = &self.theme;
        buffer.fill(theme.field);
        if item.itemState.0 & ODS_SELECTED.0 != 0 {
            buffer.fill_round_rect(self.px(2), self.px(1), width - self.px(4), height - self.px(2), self.px(RADIUS_ROW) as f32, theme.selection);
        }
        let text = combo_item_text(item.hwndItem, item.itemID as usize);
        buffer.text(&text, self.font, theme.text, RECT { left: self.px(10), top: 0, right: width - self.px(6), bottom: height }, false);
        buffer.copy_to_dc_at(item.hDC, item.rcItem.left, item.rcItem.top);
    }

    /// Dark title bar and scroll bars to match, on Windows versions that have them.
    pub fn apply_to_window(&self, hwnd: HWND) {
        crate::editor::apply_title_bar_theme(hwnd, &self.theme);
    }
}

impl Drop for Style {
    fn drop(&mut self) {
        for font in [self.font, self.bold, self.title, self.small, self.note, self.icon, self.icon_small, self.badge] {
            delete_font(font);
        }
        unsafe {
            if let Some((_, _, brush)) = self.rail.take() {
                let _ = DeleteObject(brush.into());
            }
            for brush in [self.field, self.card, self.side, self.boxed] {
                let _ = DeleteObject(brush.into());
            }
        }
    }
}

/// A card being built.
struct OpenCard {
    top: i32,
    first_control: usize,
    lines: Vec<i32>,
    boxed: bool,
    /// How far in its rows start.
    pad: i32,
}

/// A row a form's search can find: its name, what's said under it, and where it is.
#[derive(Clone, Debug, Default)]
pub struct Findable {
    pub title: String,
    pub note: String,
    /// The heading it's under, if any.
    pub heading: String,
    /// Other words that find it, such as a drop-down's choices or a button's name.
    pub words: String,
    /// What to scroll to: the row's name or its control.
    pub anchor: HWND,
}

pub struct Builder<'a> {
    pub parent: HWND,
    pub style: &'a mut Style,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    /// Every control created since the last `take_controls`.
    pub created: Vec<HWND>,
    /// Every row with a name since the last `take_found`.
    found: Vec<Findable>,
    /// The heading rows are under now.
    found_heading: String,
    /// The row a note straight after it belongs to.
    note_for: Option<usize>,
    open_card: Option<OpenCard>,
    /// Space left after the last row, which a card's edge or line replaces with its own.
    trailing: i32,
    /// Where the last switch ended, so that a note right after it can sit close.
    switch_end: i32,
    /// The name beside the row last added, so that it can be dimmed with its control.
    pub last_label: HWND,
    /// The last row with a name on the left and a control on the right, where it started, and
    /// where it ended. A note right after it goes under the name.
    last_row: Option<(HWND, HWND, i32, i32)>,
    /// The last switch, and where it started.
    last_switch: Option<(HWND, i32)>,
    /// How far a picture moved the rows beside it.
    picture_room: i32,
    /// The first control made beside the picture.
    picture_from: usize,
}

/// Space above and below a row's name, when a note runs under it.
const SWITCH_PAD_DIP: i32 = 10;

impl<'a> Builder<'a> {
    pub fn new(parent: HWND, style: &'a mut Style, x: i32, y: i32, width: i32) -> Builder<'a> {
        Builder {
            parent,
            style,
            x,
            y,
            width,
            created: Vec::new(),
            found: Vec::new(),
            found_heading: String::new(),
            note_for: None,
            open_card: None,
            trailing: 0,
            switch_end: -1,
            last_label: HWND::default(),
            last_row: None,
            last_switch: None,
            picture_room: 0,
            picture_from: 0,
        }
    }

    /// Remembers a row for searching. A note right after it is what's said under it.
    fn findable(&mut self, title: &str, anchor: HWND, words: &str) {
        self.note_for = Some(self.found.len());
        self.found.push(Findable { title: title.to_string(), note: String::new(), heading: self.found_heading.clone(), words: words.to_string(), anchor });
    }

    /// The rows made since the last call, in order, for a search to find.
    pub fn take_found(&mut self) -> Vec<Findable> {
        self.note_for = None;
        self.found_heading.clear();
        std::mem::take(&mut self.found)
    }

    fn advance(&mut self, dip: i32) {
        let gap = self.px(dip);
        self.y += gap;
        self.trailing = gap;
    }

    /// Starts a group of rows on a raised surface. The first control created inside decides when
    /// it shows.
    pub fn begin_card(&mut self) {
        let pad = self.style.card_pad();
        self.open(pad, false);
    }

    /// Starts a group that keeps a rounded box around it in the quiet look, for something that
    /// stands apart from the rows around it. Elsewhere it's an ordinary card.
    pub fn begin_box(&mut self) {
        if !self.style.quiet {
            self.begin_card();
            return;
        }
        let pad = self.px(BOX_PAD_DIP);
        self.open(pad, true);
    }

    fn open(&mut self, pad: i32, boxed: bool) {
        self.note_for = None;
        self.open_card = Some(OpenCard { top: self.y, first_control: self.created.len(), lines: Vec::new(), boxed, pad });
        self.x += pad;
        self.width -= pad * 2;
        self.y += self.px(if boxed { 4 } else { 8 });
        self.trailing = 0;
    }

    /// A picture, `size` DIP square, at the left of the rows that follow in this group, which
    /// move right to make room for it. Undone by `end_picture`.
    pub fn picture(&mut self, pixels: Vec<u8>, size_dip: i32, height_dip: i32) {
        let size = self.px(size_dip);
        let top = self.y + (self.px(height_dip) - size) / 2 + self.px(4);
        let rect = RECT { left: self.x, top, right: self.x + size, bottom: top + size };
        // It shows with the first row made after it, which `end_picture` fills in.
        self.picture_from = self.created.len();
        self.style.pictures.push(Picture { rect, anchor: HWND::default(), parent: self.parent, pixels });
        let room = size + self.px(12);
        self.x += room;
        self.width -= room;
        self.picture_room = room;
    }

    pub fn end_picture(&mut self) {
        if let (Some(anchor), Some(picture)) = (self.created.get(self.picture_from).copied(), self.style.pictures.last_mut()) {
            picture.anchor = anchor;
        }
        self.x -= self.picture_room;
        self.width += self.picture_room;
        self.picture_room = 0;
    }

    /// A thin line between two rows of a card.
    pub fn line(&mut self) {
        self.note_for = None;
        self.y += self.px(6) - self.trailing;
        let y = self.y;
        if let Some(card) = &mut self.open_card {
            card.lines.push(y);
        }
        self.y += self.px(6);
        self.trailing = 0;
    }

    pub fn end_card(&mut self) {
        self.note_for = None;
        let Some(card) = self.open_card.take() else { return };
        let pad = card.pad;
        self.y += self.px(if card.boxed { 4 } else { 8 }) - self.trailing;
        self.x -= pad;
        self.width += pad * 2;
        if let Some(anchor) = self.created.get(card.first_control) {
            let rect = RECT { left: self.x, top: card.top, right: self.x + self.width, bottom: self.y };
            self.style.cards.push(Card { rect, anchor: *anchor, parent: self.parent, lines: card.lines, boxed: card.boxed });
        }
        // With no box around a group, air is what sets it apart from the next.
        self.advance(if self.style.quiet && !card.boxed { 22 } else { 12 });
    }

    /// A box to search in, with a magnifying glass.
    pub fn search_box(&mut self, hint: &str, x: i32, y: i32, width: i32, id: i32) -> HWND {
        self.search_box_keys(hint, x, y, width, id, None)
    }

    /// A box to search in, with the keys that go to it shown at its right while it's empty.
    pub fn search_box_keys(&mut self, hint: &str, x: i32, y: i32, width: i32, id: i32, keys: Option<&str>) -> HWND {
        let pad = self.px(8);
        let glass = self.px(SEARCH_GLASS_DIP);
        let room = keys.map_or(0, |keys| Backbuffer::new(1, 1).map_or(0, |buffer| crate::ui::keycaps_width(&buffer, keys, self.style.small, self.style.icon_small, self.style.dpi)) + self.px(4));
        let hwnd = self.line_edit("", x + pad + glass, y + self.px(4), width - pad * 2 - glass - room, id);
        self.style.search_fields.push(hwnd);
        if let Some(keys) = keys {
            self.style.key_hints.push((hwnd, keys.to_string(), room));
        }
        self.hint(hwnd, hint);
        hwnd
    }

    fn create(&mut self, class: PCWSTR, text: &str, style: WINDOW_STYLE, rect: (i32, i32, i32, i32), id: i32, font: HFONT) -> HWND {
        let wide_text = wide(text);
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                PCWSTR(wide_text.as_ptr()),
                WS_CHILD | WS_VISIBLE | style,
                rect.0,
                rect.1,
                rect.2,
                rect.3,
                Some(self.parent),
                Some(HMENU(id as isize as *mut _)),
                None,
                None,
            )
        }
        .unwrap_or_default();
        unsafe {
            SendMessageW(hwnd, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
            // A label in a smooth font is drawn by Orbit, the way the rest of the form's text is.
            if class.as_wide() == w!("STATIC").as_wide() && crate::gfx::is_smooth(font) {
                let _ = SetWindowSubclass(hwnd, Some(label_proc), LABEL_SUBCLASS, 0);
            }
        }
        self.created.push(hwnd);
        hwnd
    }

    pub fn px(&self, value: i32) -> i32 {
        scale(value, self.style.dpi)
    }

    pub fn gap(&mut self, dip: i32) {
        self.y += self.px(dip);
    }

    fn text_height(&self, text: &str, font: HFONT, width: i32) -> i32 {
        // With no characters there is no real address to hand to DrawTextW.
        if text.is_empty() {
            return 0;
        }
        if let Some(height) = crate::gfx::smooth_wrapped_height(text, font, width) {
            return height;
        }
        let mut units: Vec<u16> = text.encode_utf16().collect();
        let mut rect = RECT { left: 0, top: 0, right: width, bottom: 0 };
        unsafe {
            let dc = GetDC(Some(self.parent));
            let previous = SelectObject(dc, font.into());
            DrawTextW(dc, &mut units, &mut rect, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
            SelectObject(dc, previous);
            ReleaseDC(Some(self.parent), dc);
        }
        rect.bottom
    }

    fn static_text(&mut self, text: &str, font: HFONT, id: i32) -> HWND {
        let height = self.text_height(text, font, self.width).max(self.px(18));
        let rect = (self.x, self.y, self.width, height);
        let style = WINDOW_STYLE(SS_NOPREFIX.0);
        let hwnd = self.create(w!("STATIC"), text, style, rect, id, font);
        self.y += height;
        hwnd
    }

    /// The name of the page.
    pub fn title(&mut self, text: &str) -> HWND {
        let font = self.style.title;
        let hwnd = self.static_text(text, font, 0);
        self.advance(14);
        hwnd
    }

    /// The top of a page: its badge, its name, and a line on what it's for. Gives the name and
    /// the line.
    pub fn page_header(&mut self, title: &str, about: &str, glyph: char, color: crate::gfx::Rgb) -> (HWND, HWND) {
        if self.style.quiet {
            // Just the name and a line under it, with no badge.
            let style = WINDOW_STYLE(SS_NOPREFIX.0);
            let title_height = self.px(28);
            let about_height = self.text_height(about, self.style.note, self.width).max(self.px(18));
            let title_font = self.style.title;
            let name = self.create(w!("STATIC"), title, style, (self.x, self.y, self.width, title_height), 0, title_font);
            let note_font = self.style.note;
            let line = self.create(w!("STATIC"), about, style, (self.x, self.y + title_height, self.width, about_height), ID_NOTE, note_font);
            self.y += title_height + about_height;
            self.advance(20);
            self.found_heading.clear();
            self.note_for = None;
            return (name, line);
        }
        let size = self.px(44);
        let gap = self.px(14);
        let left = self.x + size + gap;
        let width = self.width - size - gap;
        // Geist's line box is a little tall, so the line under the title sits 2px closer.
        let title_height = self.px(28);
        let about_height = self.text_height(about, self.style.note, width).max(self.px(18));
        let height = (title_height + about_height).max(size);
        let top = self.y + (height - title_height - about_height) / 2;
        let style = WINDOW_STYLE(SS_NOPREFIX.0);
        let title_font = self.style.title;
        let name = self.create(w!("STATIC"), title, style, (left, top, width, title_height), 0, title_font);
        let note_font = self.style.note;
        let line = self.create(w!("STATIC"), about, style, (left, top + title_height, width, about_height), ID_NOTE, note_font);
        self.style.badges.push(Badge { rect: RECT { left: self.x, top: self.y + (height - size) / 2, right: self.x + size, bottom: self.y + (height - size) / 2 + size }, anchor: name, parent: self.parent, color, glyph });
        self.y += height;
        self.advance(18);
        self.found_heading.clear();
        self.note_for = None;
        (name, line)
    }

    /// Starts a group of related settings.
    pub fn heading(&mut self, text: &str) -> HWND {
        self.gap(4);
        let font = self.style.bold;
        let hwnd = self.static_text(text, font, 0);
        self.advance(if self.style.quiet { 4 } else { 8 });
        self.found_heading = text.to_string();
        self.note_for = None;
        hwnd
    }

    /// A plain caption for what's below it.
    pub fn caption(&mut self, text: &str) -> HWND {
        let font = if self.style.quiet { self.style.bold } else { self.style.font };
        if self.style.quiet {
            self.gap(4);
        }
        let hwnd = self.static_text(text, font, 0);
        self.advance(if self.style.quiet { 4 } else { 6 });
        self.findable(text, hwnd, "");
        hwnd
    }

    /// Quieter text that explains something, wrapped to the column. Right after a switch it's
    /// drawn by the switch, under its name, and that switch is what's given back. Right after a
    /// drop-down, it goes under the drop-down's name.
    pub fn note(&mut self, text: &str) -> HWND {
        if let Some(row) = self.note_for.take().and_then(|at| self.found.get_mut(at)) {
            row.note = text.to_string();
        }
        if self.y == self.switch_end {
            if let Some((switch, top)) = self.last_switch.take() {
                return self.note_on_switch(switch, top, text);
            }
        }
        if let Some((label, control, top, end)) = self.last_row.take() {
            if self.y == end {
                return self.note_on_row(label, control, top, text);
            }
        }
        let font = self.style.note;
        let hwnd = self.static_text(text, font, ID_NOTE);
        self.advance(10);
        hwnd
    }

    fn note_on_switch(&mut self, switch: HWND, top: i32, text: &str) -> HWND {
        let room = self.width + self.px(16) - self.px(8) - self.style.switch_size().0 - self.px(8 + 16);
        let note_height = self.text_height(text, self.style.note, room);
        let height = self.px(SWITCH_PAD_DIP) * 2 + self.px(20) + note_height;
        unsafe {
            let _ = SetWindowPos(switch, None, 0, 0, self.width + self.px(16), height, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
        self.style.switch_notes.push((switch, text.to_string()));
        self.y = top + height;
        self.advance(2);
        self.switch_end = self.y;
        switch
    }

    fn note_on_row(&mut self, label: HWND, control: HWND, top: i32, text: &str) -> HWND {
        let mut bounds = RECT::default();
        unsafe {
            let _ = GetWindowRect(label, &mut bounds);
        }
        let label_width = bounds.right - bounds.left;
        let pad = self.px(SWITCH_PAD_DIP) - self.px(4);
        let name_height = self.px(20);
        let note_height = self.text_height(text, self.style.note, label_width).max(self.px(17));
        let control_height = self.row_control_height(control);
        let height = (pad * 2 + name_height + note_height).max(control_height + pad * 2);
        let font = self.style.note;
        let style = WINDOW_STYLE(SS_NOPREFIX.0);
        let note = self.create(w!("STATIC"), text, style, (self.x, top + pad + name_height, label_width, note_height), ID_NOTE, font);
        unsafe {
            let _ = SetWindowPos(label, None, self.x, top + pad, label_width, name_height, SWP_NOZORDER | SWP_NOACTIVATE);
            let mut place = RECT::default();
            let _ = GetWindowRect(control, &mut place);
            let mut origin = POINT { x: place.left, y: place.top };
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(self.parent, &mut origin);
            let _ = SetWindowPos(control, None, origin.x, top + (height - control_height) / 2, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
        self.y = top + height;
        self.advance(4);
        note
    }

    /// How tall a row's control looks: a drop-down's window is as tall as its open list.
    fn row_control_height(&self, control: HWND) -> i32 {
        unsafe {
            let mut info = COMBOBOXINFO { cbSize: std::mem::size_of::<COMBOBOXINFO>() as u32, ..Default::default() };
            if GetComboBoxInfo(control, &mut info).is_ok() {
                return info.rcItem.bottom - info.rcItem.top + self.px(8);
            }
            let mut place = RECT::default();
            let _ = GetWindowRect(control, &mut place);
            place.bottom - place.top
        }
    }

    /// Quiet text that changes later, with room saved for this many lines.
    pub fn note_area(&mut self, text: &str, lines: i32) -> HWND {
        let font = self.style.note;
        let height = self.px(18 * lines);
        // SS_EDITCONTROL wraps a long address that has no spaces, rather than cutting it off.
        let style = WINDOW_STYLE(SS_NOPREFIX.0 | 0x2000);
        let hwnd = self.create(w!("STATIC"), text, style, (self.x, self.y, self.width, height), ID_NOTE, font);
        self.y += height;
        self.advance(10);
        hwnd
    }

    /// Quiet text placed by hand, such as a window's status. It changes later.
    pub fn quiet_at(&mut self, x: i32, y: i32, width: i32, height: i32) -> HWND {
        let font = self.style.note;
        let style = WINDOW_STYLE(SS_NOPREFIX.0);
        self.create(w!("STATIC"), "", style, (x, y, width, height), ID_NOTE, font)
    }

    /// A control of a window class the form registers itself.
    pub fn custom(&mut self, class: PCWSTR, rect: (i32, i32, i32, i32), id: i32) -> HWND {
        let font = self.style.font;
        self.create(class, "", WS_TABSTOP, rect, id, font)
    }

    /// A row with a name on the left and a control placed by hand on the right. Gives the control's
    /// rectangle.
    pub fn labelled_row(&mut self, label: &str, width_dip: i32, height_dip: i32) -> (i32, i32, i32, i32) {
        let (width, height) = (self.control_width(width_dip), self.px(height_dip));
        self.row_label(label, self.width - width - self.px(12), height);
        self.findable(label, self.last_label, "");
        let rect = (self.x + self.width - width, self.y, width, height);
        self.y += height;
        self.advance(8);
        rect
    }

    /// A row of its own: a name, a line saying what it does, and a button. Gives the line and the
    /// button, for a row that changes.
    pub fn titled_action(&mut self, title: &str, text: &str, label: &str, id: i32, kind: ButtonKind) -> (HWND, HWND) {
        let button = self.px(ACTION_BUTTON_DIP);
        let text_width = self.width - button - self.px(16);
        let (font, small) = (self.style.font, self.style.note);
        let title_height = self.px(20);
        let text_height = self.text_height(text, small, text_width).max(self.px(18));
        let button_height = self.px(30);
        let height = (title_height + text_height).max(button_height);
        self.y += self.px(4);
        let top = self.y + (height - title_height - text_height) / 2;
        let style = WINDOW_STYLE(SS_NOPREFIX.0);
        let name = self.create(w!("STATIC"), title, style, (self.x, top, text_width, title_height), 0, font);
        let note = self.create(w!("STATIC"), text, style, (self.x, top + title_height, text_width, text_height), ID_NOTE, small);
        let hwnd = self.button_at(label, id, self.x + self.width - button, self.y + (height - button_height) / 2, button, kind);
        self.y += height;
        self.advance(14);
        self.findable(title, name, label.trim_end_matches('\u{2026}'));
        if let Some(row) = self.note_for.take().and_then(|at| self.found.get_mut(at)) {
            row.note = text.to_string();
        }
        (note, hwnd)
    }

    /// Text with no height yet, for a message that may never be needed. It makes room when it has
    /// something to say.
    pub fn collapsed_note(&mut self, id: i32) -> HWND {
        let font = self.style.note;
        let style = WINDOW_STYLE(SS_NOPREFIX.0 | 0x2000);
        // Whatever follows starts here, so that it moves down when this makes room.
        self.trailing = 0;
        self.create(w!("STATIC"), "", style, (self.x, self.y, self.width, 0), id, font)
    }

    /// A line for messages. Empty until there's something to say.
    pub fn status_at(&mut self, x: i32, y: i32, width: i32, height: i32) -> HWND {
        let font = self.style.small;
        let style = WINDOW_STYLE(SS_NOPREFIX.0);
        self.create(w!("STATIC"), "", style, (x, y, width, height), ID_STATUS_TEXT, font)
    }

    fn remember_field(&mut self, hwnd: HWND) {
        self.style.fields.push(hwnd);
        unsafe {
            // Once per window: the same subclass again only updates it.
            let _ = SetWindowSubclass(self.parent, Some(field_parent_proc), FIELD_PARENT_SUBCLASS, 0);
        }
        if self.style.is_dark() {
            unsafe {
                let _ = SetWindowTheme(hwnd, w!("DarkMode_Explorer"), PCWSTR::null());
            }
        }
    }

    fn row_label(&mut self, text: &str, width: i32, height: i32) {
        let font = self.style.font;
        let style = WINDOW_STYLE(SS_NOPREFIX.0 | SS_CENTERIMAGE.0);
        self.last_label = self.create(w!("STATIC"), text, style, (self.x, self.y, width, height), 0, font);
    }

    fn line_edit(&mut self, text: &str, x: i32, y: i32, width: i32, id: i32) -> HWND {
        let height = self.px(20);
        let style = WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32);
        let font = self.style.font;
        let hwnd = self.create(w!("EDIT"), text, style, (x, y, width, height), id, font);
        self.remember_field(hwnd);
        add_edit_keys(hwnd);
        hwnd
    }

    /// A text box across the column.
    pub fn edit(&mut self, text: &str, id: i32) -> HWND {
        let pad = self.px(8);
        let top = self.y + self.px(4);
        let hwnd = self.line_edit(text, self.x + pad, top, self.width - pad * 2, id);
        self.y += self.px(28) + self.px(12);
        hwnd
    }

    /// Grey text in an empty box, saying what leaving it empty means.
    pub fn hint(&self, edit: HWND, text: &str) {
        let text = wide(text);
        unsafe {
            SendMessageW(edit, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(text.as_ptr() as isize)));
        }
    }

    /// A name on the left and a text box of this width on the right.
    pub fn field(&mut self, label: &str, text: &str, id: i32, width_dip: i32) -> HWND {
        let row = self.px(28);
        let width = self.px(width_dip);
        self.row_label(label, self.width - width - self.px(12), row);
        let pad = self.px(8);
        let hwnd = self.line_edit(text, self.x + self.width - width + pad, self.y + self.px(4), width - pad * 2, id);
        self.y += row;
        self.advance(8);
        self.findable(label, hwnd, "");
        hwnd
    }

    /// A multi-line box, for tables and lists.
    pub fn text_area(&mut self, text: &str, rows: i32, id: i32) -> HWND {
        let (pad_x, pad_y) = (self.px(8), self.px(4));
        let height = self.px(19 * rows);
        let rect = (self.x + pad_x, self.y + pad_y, self.width - pad_x * 2, height);
        let style = WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32);
        let font = self.style.font;
        let hwnd = self.create(w!("EDIT"), &text.replace('\n', "\r\n"), style, rect, id, font);
        self.remember_field(hwnd);
        add_edit_keys(hwnd);
        sync_scroll_bar(hwnd);
        self.y += height + pad_y * 2;
        self.advance(10);
        hwnd
    }

    /// An on/off setting: the name on the left and a switch on the right. A real check box inside.
    pub fn switch(&mut self, text: &str, checked: bool, id: i32) -> HWND {
        let height = self.px(32);
        let rect = (self.x - self.px(8), self.y, self.width + self.px(16), height);
        let style = WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32);
        let font = self.style.font;
        let hwnd = self.create(w!("BUTTON"), text, style, rect, id, font);
        set_checked(hwnd, checked);
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ButtonKind::Switch as isize);
        }
        self.last_switch = Some((hwnd, self.y));
        self.y += height;
        self.advance(2);
        self.switch_end = self.y;
        self.findable(text, hwnd, "");
        hwnd
    }

    /// How wide a control beside a name is. In a narrow window the name still gets its share.
    fn control_width(&self, dip: i32) -> i32 {
        self.px(dip).min(self.width * 55 / 100)
    }

    /// How wide these choices are side by side, in pixels.
    fn segments_width(&self, items: &[&str]) -> Vec<i32> {
        let Some(buffer) = Backbuffer::new(1, 1) else { return Vec::new() };
        items.iter().map(|item| buffer.text_width(item, self.style.bold) + self.px(SEGMENT_PAD_DIP) * 2).collect()
    }

    /// A name on the left and its choices on the right: side by side when there are a few short
    /// ones, and otherwise a drop-down.
    pub fn combo(&mut self, label: &str, items: &[&str], selected: usize, id: i32) -> HWND {
        let widths = self.segments_width(items);
        let total: i32 = widths.iter().sum::<i32>() + self.px(6);
        let room = self.width * 60 / 100;
        // The quiet look keeps side-by-side choices to a few, so a row stays calm.
        let most = if self.style.quiet { 3 } else { 5 };
        if (2..=most).contains(&items.len()) && total <= room && !self.style.theme.high_contrast {
            return self.segmented(label, items, widths, total, selected, id);
        }
        self.drop_down(label, items, selected, id)
    }

    fn segmented(&mut self, label: &str, items: &[&str], widths: Vec<i32>, total: i32, selected: usize, id: i32) -> HWND {
        register_segmented();
        let row = self.px(32);
        self.row_label(label, self.width - total - self.px(12), row);
        let top = self.y;
        let rect = (self.x + self.width - total, self.y, total, row);
        let hwnd = self.create(SEGMENTED_CLASS, items.get(selected).copied().unwrap_or(""), WS_TABSTOP, rect, id, self.style.font);
        let control = Box::new(Segmented { items: items.iter().map(|item| item.to_string()).collect(), widths, selected: selected.min(items.len().saturating_sub(1)), hover: None, tracking: false, style: &*self.style as *const Style });
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(control) as isize);
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
        self.y += row;
        self.advance(8);
        self.last_row = Some((self.last_label, hwnd, top, self.y));
        self.findable(label, hwnd, &items.join(" "));
        hwnd
    }

    /// A name on the left and a drop-down on the right.
    pub fn drop_down(&mut self, label: &str, items: &[&str], selected: usize, id: i32) -> HWND {
        let row = self.px(30);
        let top = self.y;
        let width = self.control_width(COMBO_DIP);
        self.row_label(label, self.width - width - self.px(12), row);
        let rect = (self.x + self.width - width, self.y, width, self.px(240));
        let style = WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE((CBS_DROPDOWNLIST | CBS_OWNERDRAWFIXED | CBS_HASSTRINGS) as u32);
        let font = self.style.font;
        let hwnd = self.create(w!("COMBOBOX"), "", style, rect, id, font);
        // Filled before it's themed, and without redrawing after each item, which made a long
        // list cost milliseconds.
        unsafe {
            SendMessageW(hwnd, WM_SETREDRAW, Some(WPARAM(0)), None);
            SendMessageW(hwnd, CB_INITSTORAGE, Some(WPARAM(items.len())), Some(LPARAM((items.iter().map(|item| item.len() + 1).sum::<usize>() * 2) as isize)));
        }
        for item in items {
            let text = wide(item);
            unsafe {
                SendMessageW(hwnd, CB_ADDSTRING, None, Some(LPARAM(text.as_ptr() as isize)));
            }
        }
        unsafe {
            SendMessageW(hwnd, WM_SETREDRAW, Some(WPARAM(1)), None);
        }
        if self.style.is_dark() {
            unsafe {
                let _ = SetWindowTheme(hwnd, w!("DarkMode_CFD"), PCWSTR::null());
            }
        }
        unsafe {
            SendMessageW(hwnd, CB_SETCURSEL, Some(WPARAM(selected)), None);
            // The closed face, then the rows of the open list.
            SendMessageW(hwnd, CB_SETITEMHEIGHT, Some(WPARAM(usize::MAX)), Some(LPARAM(self.px(22) as isize)));
            SendMessageW(hwnd, CB_SETITEMHEIGHT, Some(WPARAM(0)), Some(LPARAM(self.px(28) as isize)));
            let surface = if self.open_card.is_some() { self.style.theme.card } else { self.style.theme.sidebar };
            let look = Box::new(ComboLook { theme: self.style.theme, surface, font: self.style.font, chevron: self.style.icon_small, dpi: self.style.dpi, quiet: self.style.quiet, hover: Cell::new(false), eat_char: Cell::new(false) });
            // Windows' own list, which opens only for a screen reader, with square corners unless told.
            let mut info = COMBOBOXINFO { cbSize: std::mem::size_of::<COMBOBOXINFO>() as u32, ..Default::default() };
            if GetComboBoxInfo(hwnd, &mut info).is_ok() {
                let corner = DWMWCP_ROUND;
                let _ = DwmSetWindowAttribute(info.hwndList, DWMWA_WINDOW_CORNER_PREFERENCE, &corner as *const _ as *const _, std::mem::size_of_val(&corner) as u32);
            }
            let _ = SetWindowSubclass(hwnd, Some(combo_proc), COMBO_SUBCLASS, Box::into_raw(look) as usize);
        }
        self.y += row;
        self.advance(8);
        self.last_row = Some((self.last_label, hwnd, top, self.y));
        self.findable(label, hwnd, &items.join(" "));
        hwnd
    }

    fn button_width(&self, text: &str) -> i32 {
        self.px(8 * text.chars().count() as i32 + 28)
    }

    pub fn button_at(&mut self, text: &str, id: i32, x: i32, y: i32, width: i32, kind: ButtonKind) -> HWND {
        let default = kind == ButtonKind::Primary;
        let style = WS_TABSTOP | WINDOW_STYLE(if default { BS_DEFPUSHBUTTON } else { BS_PUSHBUTTON } as u32);
        let height = self.px(30);
        let font = self.style.font;
        let hwnd = self.create(w!("BUTTON"), text, style, (x, y, width, height), id, font);
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, kind as isize);
        }
        hwnd
    }

    /// Buttons side by side, from the left.
    pub fn buttons(&mut self, buttons: &[(&str, i32, ButtonKind)]) -> Vec<HWND> {
        let mut x = self.x;
        let y = self.y;
        let mut out = Vec::with_capacity(buttons.len());
        for (text, id, kind) in buttons {
            let width = self.button_width(text);
            // Only the window's main button may be the default one.
            let kind = if *kind == ButtonKind::Primary { ButtonKind::Normal } else { *kind };
            out.push(self.button_at(text, *id, x, y, width, kind));
            x += width + self.px(8);
        }
        self.y += self.px(30);
        self.advance(10);
        out
    }

    /// A list the parent draws. `LBS_HASSTRINGS` keeps the text readable by screen readers.
    pub fn owner_list(&mut self, rect: (i32, i32, i32, i32), extra_style: u32, id: i32) -> HWND {
        self.list_styled(rect, WS_VSCROLL.0 | LBS_OWNERDRAWFIXED as u32 | extra_style, id)
    }

    /// A list whose rows are as tall as each needs (`WM_MEASUREITEM` as each is added), with no
    /// scroll bar, where there's no room for one. It still scrolls with the keyboard, and its
    /// owner moves it for the wheel. A list only leaves its bar out if it's made without one.
    pub fn variable_list(&mut self, rect: (i32, i32, i32, i32), id: i32) -> HWND {
        self.list_styled(rect, LBS_OWNERDRAWVARIABLE as u32, id)
    }

    fn list_styled(&mut self, rect: (i32, i32, i32, i32), extra_style: u32, id: i32) -> HWND {
        let style = WS_TABSTOP | WINDOW_STYLE((LBS_NOTIFY | LBS_HASSTRINGS | LBS_NOINTEGRALHEIGHT) as u32 | extra_style);
        let font = self.style.font;
        let hwnd = self.create(w!("LISTBOX"), "", style, rect, id, font);
        if self.style.is_dark() {
            unsafe {
                let _ = SetWindowTheme(hwnd, w!("DarkMode_Explorer"), PCWSTR::null());
            }
        }
        unsafe {
            let _ = SetWindowSubclass(hwnd, Some(list_wheel_proc), LIST_WHEEL_SUBCLASS, 0);
        }
        hwnd
    }

    /// Moves past something placed by hand, so the card's edge keeps its usual padding.
    pub fn skip(&mut self, height: i32) {
        self.y += height;
        self.trailing = 0;
    }

    /// A card's title, after a small square in its colour with its symbol, like the page's own badge.
    pub fn card_title(&mut self, text: &str, glyph: char, color: crate::gfx::Rgb) -> HWND {
        let (size, height, gap) = (self.px(26), self.px(30), self.px(10));
        let font = self.style.bold;
        let style = WINDOW_STYLE(SS_NOPREFIX.0 | SS_CENTERIMAGE.0);
        let name = self.create(w!("STATIC"), text, style, (self.x + size + gap, self.y, self.width - size - gap, height), 0, font);
        let top = self.y + (height - size) / 2;
        self.style.badges.push(Badge { rect: RECT { left: self.x, top, right: self.x + size, bottom: top + size }, anchor: name, parent: self.parent, color, glyph });
        self.y += height;
        self.advance(6);
        self.findable(text, name, "");
        name
    }

    /// A card's title, with a small button at its right.
    pub fn card_header(&mut self, text: &str, button: &str, id: i32) -> HWND {
        let height = self.px(30);
        let width = self.button_width(button).max(self.px(68));
        let font = self.style.bold;
        let style = WINDOW_STYLE(SS_NOPREFIX.0 | SS_CENTERIMAGE.0);
        let name = self.create(w!("STATIC"), text, style, (self.x, self.y, self.width - width - self.px(12), height), 0, font);
        let hwnd = self.button_at(button, id, self.x + self.width - width, self.y, width, ButtonKind::Normal);
        self.y += height;
        self.advance(8);
        self.findable(text, name, button.trim_end_matches('\u{2026}'));
        hwnd
    }

    /// A text box with a button at its right, such as Browse.
    pub fn edit_with_button(&mut self, text: &str, id: i32, button: &str, button_id: i32) -> (HWND, HWND) {
        let width = self.px(96);
        let pad = self.px(8);
        let row = self.y;
        let edit = self.line_edit(text, self.x + pad, row + self.px(5), self.width - width - self.px(8) - pad * 2, id);
        let hwnd = self.button_at(button, button_id, self.x + self.width - width, row, width, ButtonKind::Normal);
        self.y = row + self.px(30);
        self.advance(8);
        (edit, hwnd)
    }

    /// Small buttons side by side, for dropping something into a text box.
    pub fn chips(&mut self, label: &str, chips: &[(&str, i32)]) {
        let height = self.px(28);
        let font = self.style.small;
        let style = WINDOW_STYLE(SS_NOPREFIX.0 | SS_CENTERIMAGE.0);
        let label_width = self.px(52);
        self.create(w!("STATIC"), label, style, (self.x, self.y, label_width, height), ID_NOTE, font);
        let mut x = self.x + label_width;
        for (text, id) in chips {
            let width = self.px(8 * text.chars().count() as i32 + 20);
            let style = WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32);
            let hwnd = self.create(w!("BUTTON"), text, style, (x, self.y, width, height), *id, font);
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, ButtonKind::Normal as isize);
            }
            x += width + self.px(6);
        }
        self.y += height;
        self.advance(10);
    }

    pub fn take_controls(&mut self) -> Vec<HWND> {
        std::mem::take(&mut self.created)
    }
}


/// A few choices side by side, one of them chosen. It answers the same
/// messages as a drop-down list (`CB_GETCURSEL`, `CB_SETCURSEL`, `CB_GETDROPPEDSTATE`) and tells its
/// parent `CBN_SELCHANGE`, so a form can use either without knowing which it has.
struct Segmented {
    items: Vec<String>,
    /// Each choice's width, in pixels, left to right.
    widths: Vec<i32>,
    selected: usize,
    hover: Option<usize>,
    tracking: bool,
    /// The form's look. The form's `Style` outlives its controls.
    style: *const Style,
}

const SEGMENTED_CLASS: PCWSTR = w!("OrbitSegmented");

/// Which of a control's motions: how lit it is from being pointed at, and where its state shows.
pub const MOTION_HOVER: u32 = 0;
pub const MOTION_STATE: u32 = 1;
const MOTION_WIDTH: u32 = 2;
/// How far its keyboard focus shows: a ring, or a text box's accent border.
const MOTION_FOCUS: u32 = 3;
/// The outline a search leaves on a row.
const MOTION_FLASH: u32 = 4;
/// A segmented picker's parts: each one's hover, then how chosen each is.
const MOTION_PART_HOVER: u32 = 20;
const MOTION_PART_CHOSEN: u32 = 60;
/// A list's rows, each one's hover from here on.
pub const MOTION_ROWS: u32 = 1000;
/// Room either side of a choice's name.
const SEGMENT_PAD_DIP: i32 = 14;

thread_local! {
    static SEGMENTED_READY: Cell<bool> = const { Cell::new(false) };
}

fn register_segmented() {
    if SEGMENTED_READY.with(|ready| ready.replace(true)) {
        return;
    }
    unsafe {
        let module = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).unwrap_or_default();
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(segmented_proc),
            hInstance: module.into(),
            hCursor: LoadCursorW(None, IDC_HAND).unwrap_or_default(),
            lpszClassName: SEGMENTED_CLASS,
            ..Default::default()
        };
        RegisterClassExW(&class);
    }
}

fn segmented_of(hwnd: HWND) -> Option<&'static mut Segmented> {
    unsafe { (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Segmented).as_mut() }
}

impl Segmented {
    fn at(&self, x: i32, inset: i32) -> Option<usize> {
        let mut left = inset;
        for (at, width) in self.widths.iter().enumerate() {
            if x >= left && x < left + width {
                return Some(at);
            }
            left += width;
        }
        None
    }
}

/// Chooses a segment and tells the parent, as a drop-down would.
fn choose_segment(hwnd: HWND, at: usize) {
    let Some(control) = segmented_of(hwnd) else { return };
    if at >= control.items.len() || at == control.selected {
        return;
    }
    control.selected = at;
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
        let _ = SetWindowTextW(hwnd, PCWSTR(wide(&control.items[at]).as_ptr()));
        if let Ok(parent) = GetParent(hwnd) {
            let id = GetDlgCtrlID(hwnd) as usize & 0xFFFF;
            SendMessageW(parent, WM_COMMAND, Some(WPARAM(id | ((CBN_SELCHANGE as usize) << 16))), Some(LPARAM(hwnd.0 as isize)));
        }
    }
}

unsafe extern "system" fn segmented_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let Some(control) = segmented_of(hwnd) else {
            return DefWindowProcW(hwnd, message, wparam, lparam);
        };
        let style = &*control.style;
        let inset = style.px(3);
        match message {
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let mut client = RECT::default();
                let _ = GetClientRect(hwnd, &mut client);
                if let Some(mut buffer) = Backbuffer::new(client.right, client.bottom) {
                    let theme = &style.theme;
                    let (surface, _) = style.surface_of(hwnd);
                    let enabled = IsWindowEnabled(hwnd).as_bool();
                    let focused = GetFocus() == hwnd && style.focus_by_keyboard;
                    buffer.fill(surface);
                    let height = client.bottom;
                    let radius = if style.quiet { style.px(8) as f32 } else { (height / 2) as f32 };
                    let track = if style.quiet && !theme.high_contrast {
                        surface.mix(theme.text, if style.is_dark() { 0.05 } else { 0.045 })
                    } else if style.is_dark() {
                        theme.field.mix(theme.sidebar, 0.35)
                    } else {
                        theme.keycap
                    };
                    let shown = motion::follow(hwnd, MOTION_FOCUS, if focused { 1.0 } else { 0.0 }, motion::ring(focused));
                    if shown > 0.0 {
                        let ring = 1.max(style.dpi as i32 / 96);
                        buffer.fill_round_rect(0, 0, client.right, height, radius, track.mix(theme.text, shown));
                        buffer.fill_round_rect(ring, ring, client.right - ring * 2, height - ring * 2, radius - ring as f32, track);
                    } else {
                        buffer.fill_round_rect(0, 0, client.right, height, radius, track);
                    }
                    // The chosen part glides from the last choice to this one, under the names.
                    let chosen_left = inset + control.widths.iter().take(control.selected).sum::<i32>();
                    let chosen_width = control.widths.get(control.selected).copied().unwrap_or(0);
                    // Wherever it is on its way, between pixels too, so it glides evenly.
                    let left = motion::follow(hwnd, MOTION_STATE, chosen_left as f32, motion::SLIDE);
                    let width = motion::follow(hwnd, MOTION_WIDTH, chosen_width as f32, motion::SLIDE);
                    let (top, tall) = (inset as f32, (height - inset * 2) as f32);
                    if style.quiet && !theme.high_contrast {
                        let lift = if style.is_dark() { surface.mix(theme.text, 0.13) } else { crate::gfx::Rgb(255, 255, 255) };
                        let lift = if enabled { lift } else { lift.mix(track, 0.5) };
                        if style.is_dark() {
                            buffer.fill_round_rect_at(left, top, width, tall, radius - inset as f32, lift);
                        } else {
                            // A hairline keeps white on near-white from vanishing.
                            let line = 1.max(style.dpi as i32 / 96) as f32;
                            buffer.fill_round_rect_at(left, top, width, tall, radius - inset as f32, style.outline());
                            buffer.fill_round_rect_at(left + line, top + line, width - line * 2.0, tall - line * 2.0, radius - inset as f32 - line, lift);
                        }
                    } else {
                        let lift = if style.is_dark() { theme.keycap_on_selection } else { theme.card };
                        let lift = if enabled { lift } else { lift.mix(track, 0.5) };
                        buffer.fill_round_rect_at(left, top, width, tall, radius - inset as f32, lift);
                    }
                    let mut left = inset;
                    for (at, width) in control.widths.iter().enumerate() {
                        let chosen = at == control.selected;
                        let part = RECT { left, top: 0, right: left + width, bottom: height };
                        // A name brightens as it's pointed at or chosen, in step with the lift.
                        let lit = motion::follow(hwnd, MOTION_PART_HOVER + at as u32, if control.hover == Some(at) { 1.0 } else { 0.0 }, motion::HOVER);
                        let picked = motion::follow(hwnd, MOTION_PART_CHOSEN + at as u32, if chosen { 1.0 } else { 0.0 }, motion::SLIDE);
                        let ink = if enabled { theme.secondary.mix(theme.text, lit.max(picked)) } else { theme.tertiary };
                        let font = if chosen && !style.quiet { style.bold } else { style.font };
                        buffer.text_centered(&control.items[at], font, ink, part);
                        left += width;
                    }
                    buffer.copy_to_dc(dc);
                }
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            CB_GETCURSEL => LRESULT(control.selected as isize),
            CB_GETCOUNT => LRESULT(control.items.len() as isize),
            CB_GETDROPPEDSTATE => LRESULT(0),
            CB_SETCURSEL => {
                if wparam.0 < control.items.len() {
                    control.selected = wparam.0;
                    let _ = SetWindowTextW(hwnd, PCWSTR(wide(&control.items[wparam.0]).as_ptr()));
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(control.selected as isize)
            }
            WM_GETDLGCODE => LRESULT(DLGC_WANTARROWS as isize),
            WM_KEYDOWN => {
                let key = wparam.0 as u16;
                let last = control.items.len().saturating_sub(1);
                let next = match key {
                    0x25 | 0x26 => Some(control.selected.saturating_sub(1)),
                    0x27 | 0x28 => Some((control.selected + 1).min(last)),
                    0x24 => Some(0),
                    0x23 => Some(last),
                    _ => None,
                };
                if let Some(next) = next {
                    choose_segment(hwnd, next);
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, message, wparam, lparam)
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let _ = SetFocus(Some(hwnd));
                if let Some(at) = control.at((lparam.0 & 0xFFFF) as i16 as i32, inset) {
                    choose_segment(hwnd, at);
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let hover = control.at((lparam.0 & 0xFFFF) as i16 as i32, inset);
                if hover != control.hover {
                    control.hover = hover;
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                if !control.tracking {
                    control.tracking = true;
                    let mut track = windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT>() as u32,
                        dwFlags: windows::Win32::UI::Input::KeyboardAndMouse::TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::TrackMouseEvent(&mut track);
                }
                LRESULT(0)
            }
            0x02A3 => {
                // WM_MOUSELEAVE
                control.tracking = false;
                control.hover = None;
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_SETFOCUS | WM_KILLFOCUS | WM_ENABLE => {
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_NCDESTROY => {
                motion::forget(hwnd);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(control as *mut Segmented));
                DefWindowProcW(hwnd, message, wparam, lparam)
            }
            _ => DefWindowProcW(hwnd, message, wparam, lparam),
        }
    }
}

const COMBO_SUBCLASS: usize = 1;

/// What a drop-down's closed face needs. The fonts belong to the form's `Style`, which outlives its controls.
/// Where a quiet drop-down's face starts: its value and chevron, right-aligned, and no wider.
fn combo_face_left(hwnd: HWND, look: &ComboLook, right: i32) -> i32 {
    let px = |value: i32| scale(value, look.dpi);
    let selected = unsafe { SendMessageW(hwnd, CB_GETCURSEL, None, None).0 };
    let text = if selected >= 0 { combo_item_text(hwnd, selected as usize) } else { String::new() };
    let width = Backbuffer::new(1, 1).map_or(0, |buffer| buffer.text_width(&text, look.font));
    (right - px(24) - width - px(10)).max(0)
}

struct ComboLook {
    theme: Theme,
    /// What's behind the control, showing at its rounded corners.
    surface: crate::gfx::Rgb,
    font: HFONT,
    chevron: HFONT,
    dpi: u32,
    /// Only the value and a chevron until pointed at, focused or open.
    quiet: bool,
    hover: Cell<bool>,
    /// The next character is from the key that closed the list.
    eat_char: Cell<bool>,
}

fn combo_item_text(combo: HWND, index: usize) -> String {
    unsafe {
        let len = SendMessageW(combo, CB_GETLBTEXTLEN, Some(WPARAM(index)), None).0;
        if len <= 0 {
            return String::new();
        }
        let mut buffer = vec![0u16; len as usize + 1];
        let copied = SendMessageW(combo, CB_GETLBTEXT, Some(WPARAM(index)), Some(LPARAM(buffer.as_mut_ptr() as isize))).0;
        String::from_utf16_lossy(&buffer[..copied.max(0) as usize])
    }
}

/// Paints a closed drop-down like the text boxes around it. Everything else stays the control's own.
unsafe extern "system" fn combo_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, data: usize) -> LRESULT {
    unsafe {
        let look = &*(data as *const ComboLook);
        match message {
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let mut client = RECT::default();
                let _ = GetClientRect(hwnd, &mut client);
                if let Some(mut buffer) = Backbuffer::new(client.right, client.bottom) {
                    let theme = &look.theme;
                    let px = |value: i32| scale(value, look.dpi);
                    buffer.fill(look.surface);
                    let enabled = IsWindowEnabled(hwnd).as_bool();
                    if look.quiet && !theme.high_contrast {
                        let focused = GetFocus() == hwnd;
                        let open = SendMessageW(hwnd, CB_GETDROPPEDSTATE, None, None).0 != 0;
                        let strong = enabled && (focused || open);
                        let lit = motion::follow(hwnd, MOTION_HOVER, if enabled && (look.hover.get() || strong) { 1.0 } else { 0.0 }, motion::HOVER);
                        let firm = motion::follow(hwnd, MOTION_STATE, if strong { 1.0 } else { 0.0 }, motion::HOVER);
                        if lit > 0.0 {
                            // Only around the value and its chevron, not the blank space before them.
                            let left = combo_face_left(hwnd, look, client.right);
                            let fill = theme.selection.mix(look.surface, 0.4 - 0.2 * firm);
                            buffer.fill_round_rect(left, 0, client.right - left, client.bottom, px(7) as f32, look.surface.mix(fill, lit));
                        }
                        // The value sits against its chevron, at the right, as a row's value does.
                        let chevron = RECT { left: client.right - px(24), top: 0, right: client.right - px(6), bottom: client.bottom };
                        let selected = SendMessageW(hwnd, CB_GETCURSEL, None, None).0;
                        if selected >= 0 {
                            let text = combo_item_text(hwnd, selected as usize);
                            let ink = if enabled { theme.text } else { theme.tertiary };
                            buffer.text(&text, look.font, ink, RECT { left: px(8), top: 0, right: chevron.left, bottom: client.bottom }, true);
                        }
                        let ink = if enabled { theme.secondary } else { theme.tertiary };
                        buffer.text_centered("", look.chevron, ink, chevron);
                        buffer.copy_to_dc(dc);
                        let _ = EndPaint(hwnd, &ps);
                        return LRESULT(0);
                    }
                    let lift = motion::follow(hwnd, MOTION_FOCUS, if GetFocus() == hwnd { 1.0 } else { 0.0 }, motion::HOVER);
                    let border = theme.divider.mix(theme.accent, lift);
                    let inset = 1.max(look.dpi as i32 / 96);
                    buffer.fill_round_rect(0, 0, client.right, client.bottom, px(RADIUS_FIELD) as f32, border);
                    let fill = if enabled { theme.field } else { theme.field.mix(look.surface, 0.5) };
                    buffer.fill_round_rect(inset, inset, client.right - inset * 2, client.bottom - inset * 2, (px(RADIUS_FIELD) - inset) as f32, fill);
                    let selected = SendMessageW(hwnd, CB_GETCURSEL, None, None).0;
                    if selected >= 0 {
                        let text = combo_item_text(hwnd, selected as usize);
                        let ink = if enabled { theme.text } else { theme.tertiary };
                        buffer.text(&text, look.font, ink, RECT { left: px(10), top: 0, right: client.right - px(28), bottom: client.bottom }, false);
                    }
                    let glyph = "\u{E70D}";
                    let ink = if enabled { theme.secondary } else { theme.tertiary };
                    buffer.text_centered(glyph, look.chevron, ink, RECT { left: client.right - px(28), top: 0, right: client.right - px(4), bottom: client.bottom });
                    buffer.copy_to_dc(dc);
                }
                let _ = EndPaint(hwnd, &ps);
                return LRESULT(0);
            }
            WM_SETFOCUS | WM_KILLFOCUS => {
                if message == WM_KILLFOCUS
                    && let Some(menu) = menu_for(hwnd)
                {
                    close_menu(menu, None);
                }
                let result = DefSubclassProc(hwnd, message, wparam, lparam);
                let _ = InvalidateRect(Some(hwnd), None, false);
                return result;
            }
            // With a screen reader running, Windows' own list opens, which it can follow row by row.
            _ if matches!(message, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | CB_SHOWDROPDOWN | CB_GETDROPPEDSTATE | WM_GETDLGCODE | WM_KEYDOWN | WM_SYSKEYDOWN | WM_CHAR | WM_SYSCHAR)
                && menu_for(hwnd).is_none()
                && !look.eat_char.get()
                && screen_reader_on() => {}
            // Otherwise Windows' own list never opens: Orbit's does, by `open_menu`.
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                if IsWindowEnabled(hwnd).as_bool() {
                    if GetFocus() != hwnd {
                        let _ = SetFocus(Some(hwnd));
                    }
                    match menu_for(hwnd) {
                        Some(menu) => close_menu(menu, None),
                        None => open_menu(hwnd, look),
                    }
                }
                return LRESULT(0);
            }
            CB_SHOWDROPDOWN => {
                match (wparam.0 != 0, menu_for(hwnd)) {
                    (true, None) => open_menu(hwnd, look),
                    (false, Some(menu)) => close_menu(menu, None),
                    _ => {}
                }
                return LRESULT(1);
            }
            CB_GETDROPPEDSTATE => return LRESULT(menu_for(hwnd).is_some() as isize),
            // While the list is open, every key is its own, Esc and Enter too. Tab still moves on,
            // closing it.
            WM_GETDLGCODE if menu_for(hwnd).is_some() => {
                let asked = (lparam.0 as *const MSG).as_ref();
                if asked.is_some_and(|m| m.message == WM_KEYDOWN && m.wParam.0 as u16 == VK_TAB.0) {
                    if let Some(menu) = menu_for(hwnd) {
                        close_menu(menu, None);
                    }
                    return DefSubclassProc(hwnd, message, wparam, lparam);
                }
                return LRESULT(DLGC_WANTALLKEYS as isize);
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let key = wparam.0 as u16;
                let alt = message == WM_SYSKEYDOWN;
                look.eat_char.set(false);
                if let Some(menu) = menu_for(hwnd) {
                    // Alt with an arrow closes it again, as it opened it.
                    if (alt && (key == VK_UP.0 || key == VK_DOWN.0)) || (!alt && menu_key(menu, key)) {
                        if alt {
                            close_menu(menu, None);
                        }
                        // The character Windows makes of the key that closed it (Enter, Esc or
                        // Space) isn't for the field: a space would choose by its first letter.
                        look.eat_char.set(menu_for(hwnd).is_none());
                        return LRESULT(0);
                    }
                    // Tab, and Alt+F4, leave it unchosen and go on as usual. Other keys, such as Shift or
                    // Ctrl on their own, don't reach a field whose list is open.
                    if key != VK_TAB.0 && !(alt && key == VK_F4.0) {
                        return LRESULT(0);
                    }
                    close_menu(menu, None);
                } else if if alt { key == VK_UP.0 || key == VK_DOWN.0 } else { key == VK_F4.0 || key == VK_SPACE.0 } {
                    open_menu(hwnd, look);
                    return LRESULT(0);
                }
            }
            WM_CHAR | WM_SYSCHAR if look.eat_char.get() => {
                look.eat_char.set(false);
                if matches!(wparam.0 as u32, 0x0D | 0x1B | 0x20) {
                    return LRESULT(0);
                }
            }
            WM_CHAR | WM_SYSCHAR if menu_for(hwnd).is_some() => {
                if let (Some(menu), Some(typed)) = (menu_for(hwnd), char::from_u32(wparam.0 as u32))
                    && !typed.is_control()
                    && typed != ' '
                {
                    menu_char(menu, typed);
                }
                return LRESULT(0);
            }
            WM_SHOWWINDOW if wparam.0 == 0 => {
                if let Some(menu) = menu_for(hwnd) {
                    close_menu(menu, None);
                }
            }
            WM_ENABLE if wparam.0 == 0 => {
                if let Some(menu) = menu_for(hwnd) {
                    close_menu(menu, None);
                }
            }
            // The quiet face is only as wide as its value: the blank space before it belongs to
            // the row, so pointing or clicking there does nothing.
            WM_NCHITTEST if look.quiet && !look.theme.high_contrast && menu_for(hwnd).is_none() => {
                let mut point = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
                let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut point);
                let mut client = RECT::default();
                let _ = GetClientRect(hwnd, &mut client);
                if point.x < combo_face_left(hwnd, look, client.right) {
                    return LRESULT(HTTRANSPARENT as isize);
                }
            }
            WM_MOUSEMOVE if look.quiet && !look.hover.get() => {
                look.hover.set(true);
                let mut track = windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT>() as u32,
                    dwFlags: windows::Win32::UI::Input::KeyboardAndMouse::TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::TrackMouseEvent(&mut track);
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            // WM_MOUSELEAVE
            0x02A3 if look.quiet => {
                look.hover.set(false);
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            // A closed drop-down would change its value on a wheel turn. Scroll the page instead.
            // An open one scrolls its list.
            WM_MOUSEWHEEL => {
                if let Some(menu) = menu_for(hwnd) {
                    return SendMessageW(menu, message, Some(wparam), Some(lparam));
                }
                // Windows' own list, open for a screen reader, scrolls as it always has.
                if DefSubclassProc(hwnd, CB_GETDROPPEDSTATE, WPARAM(0), LPARAM(0)).0 != 0 {
                    return DefSubclassProc(hwnd, message, wparam, lparam);
                }
                if let Ok(parent) = GetParent(hwnd) {
                    return SendMessageW(parent, message, Some(wparam), Some(lparam));
                }
                return LRESULT(0);
            }
            WM_NCDESTROY => {
                if let Some(menu) = menu_for(hwnd) {
                    close_menu(menu, None);
                }
                let _ = RemoveWindowSubclass(hwnd, Some(combo_proc), COMBO_SUBCLASS);
                drop(Box::from_raw(data as *mut ComboLook));
            }
            _ => {}
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}

// --- A drop-down's open list -------------------------------------------------------------------
//
// Windows' own list for a drop-down is a plain box with a system border, stuck to the field, that
// moves its highlight as the pointer passes and shows no sign of the current value. The drop-down
// stays a real `COMBOBOX`, which screen readers and the forms know, but its list is this popup:
// a raised panel a little below the field, rounded and shadowed by Windows, with padded rows, a
// soft highlight, and a check by the value chosen now. It fades in. The field keeps the keyboard,
// and its subclass hands keys here while the list is open.

const MENU_CLASS: PCWSTR = w!("OrbitDropMenu");
/// Room around the rows, inside the panel's edge.
const MENU_PAD_DIP: i32 = 4;
const MENU_ROW_DIP: i32 = 30;
/// The gap between the field and the panel.
const MENU_GAP_DIP: i32 = 4;
/// The most rows shown at once. A longer list scrolls with the wheel or the keys.
const MENU_MOST_ROWS: usize = 10;
/// Room at the right of a row for the check.
const MENU_CHECK_DIP: i32 = 30;
const MENU_FADE: std::time::Duration = std::time::Duration::from_millis(110);
/// How far the panel drifts into place as it fades in.
const MENU_DRIFT_DIP: f32 = 4.0;

struct Menu {
    combo: HWND,
    /// The field's look. It outlives the menu: the field closes the menu as it goes.
    look: *const ComboLook,
    items: Vec<String>,
    /// The value when the list opened, which carries the check.
    current: usize,
    /// The row the pointer or the keys are on.
    hot: Option<usize>,
    /// The first row shown, in a list that scrolls.
    top: usize,
    shown: usize,
    opened: std::time::Instant,
    /// Where the panel rests, and whether it opened above the field.
    rest: (i32, i32),
    above: bool,
    /// A press began on one of its rows, so letting go there chooses it.
    pressed: bool,
    /// The pointer has been over the panel since it opened.
    entered: bool,
    /// Wheel movement not yet a whole notch.
    wheel: i32,
}

thread_local! {
    static MENU_READY: Cell<bool> = const { Cell::new(false) };
    /// The open list, if any. Only one is ever open.
    static OPEN_MENU: Cell<Option<HWND>> = const { Cell::new(None) };
}

fn menu_of(hwnd: HWND) -> Option<&'static mut Menu> {
    unsafe { (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Menu).as_mut() }
}

/// The open list's window, if it belongs to this drop-down.
fn menu_for(combo: HWND) -> Option<HWND> {
    OPEN_MENU.with(|open| open.get()).filter(|menu| menu_of(*menu).is_some_and(|m| m.combo == combo))
}

/// Whether a screen reader is running, which follows Windows' own list better than Orbit's.
fn screen_reader_on() -> bool {
    let mut on = windows::core::BOOL(0);
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETSCREENREADER, 0, Some(&mut on as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    on.as_bool()
}

/// Whether any drop-down's list is open.
pub fn menu_is_open() -> bool {
    OPEN_MENU.with(|open| open.get()).is_some()
}

fn register_menu() {
    if MENU_READY.with(|ready| ready.replace(true)) {
        return;
    }
    unsafe {
        let module = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).unwrap_or_default();
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(menu_proc),
            hInstance: module.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: MENU_CLASS,
            ..Default::default()
        };
        RegisterClassExW(&class);
    }
}

/// The panel's colours: its fill, a row's highlight, and its edge.
fn menu_colors(look: &ComboLook) -> (crate::gfx::Rgb, crate::gfx::Rgb, crate::gfx::Rgb) {
    let theme = &look.theme;
    if theme.high_contrast {
        return (theme.field, theme.selection, theme.text);
    }
    if look.surface.0 < 128 {
        // A step up from the page, as something raised over it is.
        let fill = look.surface.mix(theme.text, 0.065);
        (fill, fill.mix(theme.text, 0.085), look.surface.mix(theme.text, 0.15))
    } else {
        let fill = crate::gfx::Rgb(255, 255, 255);
        (fill, fill.mix(theme.text, 0.055), fill.mix(theme.text, 0.13))
    }
}

/// Opens the list by its drop-down, unless it's open already.
fn open_menu(combo: HWND, look: &ComboLook) {
    if menu_for(combo).is_some() {
        return;
    }
    close_any_menu();
    register_menu();
    unsafe {
        let count = SendMessageW(combo, CB_GETCOUNT, None, None).0.max(0) as usize;
        if count == 0 {
            return;
        }
        let items: Vec<String> = (0..count).map(|at| combo_item_text(combo, at)).collect();
        let current = SendMessageW(combo, CB_GETCURSEL, None, None).0;
        let current = if current >= 0 { current as usize } else { usize::MAX };
        let px = |value: i32| scale(value, look.dpi);
        let shown = count.min(MENU_MOST_ROWS);
        // As wide as the field's face, or as its longest choice needs. A quiet field's face is
        // only its value, so the list doesn't span the blank space before it.
        let widest = Backbuffer::new(1, 1).map_or(0, |buffer| items.iter().map(|item| buffer.text_width(item, look.font)).max().unwrap_or(0));
        let mut field = RECT::default();
        let _ = GetWindowRect(combo, &mut field);
        let face = if look.quiet && !look.theme.high_contrast { field.left + combo_face_left(combo, look, field.right - field.left) } else { field.left };
        let width = (field.right - face).max(widest + px(14) + px(MENU_CHECK_DIP) + px(MENU_PAD_DIP) * 2);
        let height = px(MENU_PAD_DIP) * 2 + px(MENU_ROW_DIP) * shown as i32;
        // Under the field, lined up with its right edge, where its value is. Above it when
        // there's no room below, and always on the screen.
        let monitor = MonitorFromWindow(combo, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let work = if GetMonitorInfoW(monitor, &mut info).as_bool() { info.rcWork } else { RECT { left: i32::MIN / 4, top: i32::MIN / 4, right: i32::MAX / 4, bottom: i32::MAX / 4 } };
        let x = (field.right - width).clamp(work.left, (work.right - width).max(work.left));
        let below = field.bottom + px(MENU_GAP_DIP);
        let above = below + height > work.bottom && field.top - px(MENU_GAP_DIP) - height >= work.top;
        let y = if above { field.top - px(MENU_GAP_DIP) - height } else { below.min((work.bottom - height).max(work.top)) };
        let hot = (current < count).then_some(current);
        let top = match hot {
            Some(at) if at >= shown => (at + 1 - shown).min(count - shown),
            _ => 0,
        };
        let moving = motion::enabled();
        let owner = GetAncestor(combo, GA_ROOT);
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            MENU_CLASS,
            w!(""),
            WS_POPUP,
            x,
            y,
            width,
            height,
            Some(owner),
            None,
            None,
            None,
        ) else {
            return;
        };
        let menu = Box::new(Menu { combo, look: look as *const ComboLook, items, current, hot, top, shown, opened: std::time::Instant::now(), rest: (x, y), above, pressed: false, entered: false, wheel: 0 });
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(menu) as isize);
        // Rounded by Windows, which then gives it a shadow that follows the corners, and an
        // edge in the panel's own colour instead of the system's.
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corner as *const _ as *const _, std::mem::size_of_val(&corner) as u32);
        let edge = menu_colors(look).2.colorref();
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &edge as *const _ as *const _, std::mem::size_of_val(&edge) as u32);
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), if moving { 0 } else { 255 }, LWA_ALPHA);
        OPEN_MENU.with(|open| open.set(Some(hwnd)));
        notify_parent(combo, CBN_DROPDOWN);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = UpdateWindow(hwnd);
        // Clicks anywhere come here while it's open, so one outside closes it.
        SetCapture(hwnd);
        if moving {
            if motion::drive(hwnd, menu_step) {
                menu_step(hwnd);
            } else {
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
            }
        }
        let _ = InvalidateRect(Some(combo), None, false);
    }
}

/// Tells a drop-down's parent what happened, as a drop-down does.
fn notify_parent(combo: HWND, notification: u32) {
    unsafe {
        if let Ok(parent) = GetParent(combo) {
            let id = GetDlgCtrlID(combo) as usize & 0xFFFF;
            SendMessageW(parent, WM_COMMAND, Some(WPARAM(id | ((notification as usize) << 16))), Some(LPARAM(combo.0 as isize)));
        }
    }
}

/// One frame of the list fading in and settling into place.
fn menu_step(hwnd: HWND) -> bool {
    let Some(menu) = menu_of(hwnd) else { return false };
    let look = unsafe { &*menu.look };
    let t = crate::motion::progress(menu.opened, MENU_FADE, std::time::Instant::now());
    let shown = crate::motion::ease_out(t);
    let drift = (MENU_DRIFT_DIP * (1.0 - shown) * look.dpi as f32 / 96.0).round() as i32;
    let (x, y) = menu.rest;
    let y = if menu.above { y + drift } else { y - drift };
    unsafe {
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), (shown * 255.0).round() as u8, LWA_ALPHA);
        let _ = SetWindowPos(hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
    t < 1.0
}

/// Windows' own list for a drop-down, which never shows. For the self-check.
#[cfg(debug_assertions)]
pub fn combo_list(combo: HWND) -> Option<HWND> {
    let mut info = COMBOBOXINFO { cbSize: std::mem::size_of::<COMBOBOXINFO>() as u32, ..Default::default() };
    unsafe { GetComboBoxInfo(combo, &mut info).ok()? };
    Some(info.hwndList)
}

/// For the preview: puts the highlight on a row of the open list.
pub fn preview_menu_hover(row: usize) {
    if let Some(hwnd) = OPEN_MENU.with(|open| open.get())
        && let Some(menu) = menu_of(hwnd)
    {
        menu.set_hot(row);
        motion::settle(hwnd, MOTION_ROWS + row as u32, 1.0);
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

/// For the preview: the open list's window, where it is on the screen, and the colour of its edge.
pub fn preview_menu() -> Option<(HWND, RECT, crate::gfx::Rgb)> {
    let hwnd = OPEN_MENU.with(|open| open.get())?;
    let menu = menu_of(hwnd)?;
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect).ok()? };
    Some((hwnd, rect, menu_colors(unsafe { &*menu.look }).2))
}

/// Closes whichever list is open, choosing nothing.
pub fn close_any_menu() {
    if let Some(menu) = OPEN_MENU.with(|open| open.get()) {
        close_menu(menu, None);
    }
}

/// Closes the list. If a row was chosen, it becomes the drop-down's value and the parent hears
/// about it as from a drop-down: the change, then the list closing.
fn close_menu(hwnd: HWND, chosen: Option<usize>) {
    let Some(menu) = menu_of(hwnd) else { return };
    if OPEN_MENU.with(|open| open.get()) != Some(hwnd) {
        return;
    }
    OPEN_MENU.with(|open| open.set(None));
    let combo = menu.combo;
    let changed = chosen.filter(|at| *at != menu.current && *at < menu.items.len());
    unsafe {
        if GetCapture() == hwnd {
            let _ = ReleaseCapture();
        }
        let _ = DestroyWindow(hwnd);
        if let Some(at) = changed {
            SendMessageW(combo, CB_SETCURSEL, Some(WPARAM(at)), None);
            notify_parent(combo, CBN_SELCHANGE);
        }
        notify_parent(combo, CBN_CLOSEUP);
        // Drawn now, with its new value, in case a picture is taken of the window before the next
        // paint, as a change of theme does.
        let _ = RedrawWindow(Some(combo), None, None, RDW_INVALIDATE | RDW_UPDATENOW);
    }
}

impl Menu {
    /// The row under a point in the panel.
    fn row_at(&self, x: i32, y: i32, width: i32) -> Option<usize> {
        let look = unsafe { &*self.look };
        let px = |value: i32| scale(value, look.dpi);
        if x < 0 || x >= width || y < px(MENU_PAD_DIP) {
            return None;
        }
        let row = ((y - px(MENU_PAD_DIP)) / px(MENU_ROW_DIP)) as usize;
        (row < self.shown).then_some(self.top + row).filter(|at| *at < self.items.len())
    }

    /// Moves the highlight, scrolling to keep it in sight.
    fn set_hot(&mut self, at: usize) {
        let at = at.min(self.items.len().saturating_sub(1));
        self.hot = Some(at);
        if at < self.top {
            self.top = at;
        } else if at >= self.top + self.shown {
            self.top = at + 1 - self.shown;
        }
    }

    fn scroll(&mut self, rows: i32) {
        let most = self.items.len().saturating_sub(self.shown) as i32;
        self.top = (self.top as i32 + rows).clamp(0, most) as usize;
    }
}

/// A key for an open list, passed on by its drop-down, which keeps the keyboard. True if used.
fn menu_key(hwnd: HWND, key: u16) -> bool {
    let Some(menu) = menu_of(hwnd) else { return false };
    let last = menu.items.len().saturating_sub(1);
    let hot = menu.hot;
    let page = menu.shown.saturating_sub(1).max(1);
    let next = match key {
        k if k == VK_DOWN.0 => Some(hot.map_or(0, |at| (at + 1).min(last))),
        k if k == VK_UP.0 => Some(hot.map_or(last, |at| at.saturating_sub(1))),
        k if k == VK_HOME.0 => Some(0),
        k if k == VK_END.0 => Some(last),
        k if k == VK_NEXT.0 => Some(hot.map_or(0, |at| (at + page).min(last))),
        k if k == VK_PRIOR.0 => Some(hot.map_or(0, |at| at.saturating_sub(page))),
        _ => None,
    };
    if let Some(next) = next {
        menu.set_hot(next);
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
        return true;
    }
    if key == VK_RETURN.0 || key == VK_SPACE.0 {
        close_menu(hwnd, hot);
        return true;
    }
    if key == VK_ESCAPE.0 || key == VK_F4.0 {
        close_menu(hwnd, None);
        return true;
    }
    false
}

/// A typed letter moves to the next choice that starts with it.
fn menu_char(hwnd: HWND, typed: char) {
    let Some(menu) = menu_of(hwnd) else { return };
    let lower = |c: char| c.to_lowercase().next().unwrap_or(c);
    let typed = lower(typed);
    let count = menu.items.len();
    let from = menu.hot.map_or(0, |at| at + 1);
    let found = (0..count).map(|step| (from + step) % count).find(|at| menu.items[*at].chars().next().map(lower) == Some(typed));
    if let Some(at) = found {
        menu.set_hot(at);
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

unsafe extern "system" fn menu_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let Some(menu) = menu_of(hwnd) else {
            return DefWindowProcW(hwnd, message, wparam, lparam);
        };
        let point = || ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
        let mut client = RECT::default();
        let _ = GetClientRect(hwnd, &mut client);
        let inside = |x: i32, y: i32| x >= 0 && y >= 0 && x < client.right && y < client.bottom;
        match message {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                if let Some(mut buffer) = Backbuffer::new(client.right, client.bottom) {
                    paint_menu(&mut buffer, hwnd, menu, client);
                    buffer.copy_to_dc(dc);
                }
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = point();
                if inside(x, y) {
                    menu.entered = true;
                }
                if let Some(at) = menu.row_at(x, y, client.right)
                    && menu.hot != Some(at)
                {
                    menu.hot = Some(at);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let (x, y) = point();
                if !inside(x, y) {
                    // Outside it, a click only closes the list, as anywhere in Windows. That
                    // includes the field itself, so a second click there closes it.
                    close_menu(hwnd, None);
                    return LRESULT(0);
                }
                menu.pressed = menu.row_at(x, y, client.right).is_some();
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = point();
                // A click on a row chooses it. So does pressing on the field and letting go on a
                // row after moving there, but not the let-go of the click that opened the list.
                let meant = menu.pressed || menu.entered;
                menu.pressed = false;
                if let Some(at) = menu.row_at(x, y, client.right)
                    && meant
                {
                    close_menu(hwnd, Some(at));
                }
                LRESULT(0)
            }
            WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN => {
                let (x, y) = point();
                if !inside(x, y) {
                    close_menu(hwnd, None);
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                // A row a notch. A touchpad's small steps add up to one.
                menu.wheel += (wparam.0 >> 16) as u16 as i16 as i32;
                let rows = menu.wheel / 120;
                if rows != 0 {
                    menu.wheel -= rows * 120;
                    menu.scroll(-rows);
                    // The highlight follows the row now under the pointer.
                    let mut point = POINT::default();
                    let _ = GetCursorPos(&mut point);
                    let _ = ScreenToClient(hwnd, &mut point);
                    if let Some(at) = menu.row_at(point.x, point.y, client.right) {
                        menu.hot = Some(at);
                    }
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                // Something else took the mouse: another window, a menu, a switch of apps.
                if HWND(lparam.0 as *mut _) != hwnd {
                    close_menu(hwnd, None);
                }
                LRESULT(0)
            }
            WM_NCDESTROY => {
                motion::forget(hwnd);
                if OPEN_MENU.with(|open| open.get()) == Some(hwnd) {
                    OPEN_MENU.with(|open| open.set(None));
                }
                let pointer = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut Menu;
                if !pointer.is_null() {
                    drop(Box::from_raw(pointer));
                }
                DefWindowProcW(hwnd, message, wparam, lparam)
            }
            _ => DefWindowProcW(hwnd, message, wparam, lparam),
        }
    }
}

/// The panel and its rows.
fn paint_menu(buffer: &mut Backbuffer, hwnd: HWND, menu: &Menu, client: RECT) {
    let look = unsafe { &*menu.look };
    let px = |value: i32| scale(value, look.dpi);
    let theme = &look.theme;
    let (fill, highlight, _) = menu_colors(look);
    buffer.fill(fill);
    let (pad, row, check) = (px(MENU_PAD_DIP), px(MENU_ROW_DIP), px(MENU_CHECK_DIP));
    for line in 0..menu.shown {
        let at = menu.top + line;
        let Some(item) = menu.items.get(at) else { break };
        let top = pad + row * line as i32;
        // The highlight comes in quickly and leaves at the usual pace, so a sweep down the list
        // doesn't leave a trail.
        let hot = menu.hot == Some(at);
        let lit = motion::follow(hwnd, MOTION_ROWS + at as u32, if hot { 1.0 } else { 0.0 }, motion::row(hot));
        if lit > 0.0 {
            buffer.fill_round_rect(pad, top, client.right - pad * 2, row, px(6) as f32, fill.mix(highlight, lit));
        }
        let chosen = at == menu.current;
        // The other choices sit a little quieter than the one that's chosen or pointed at.
        let ink = if chosen || hot || theme.high_contrast { theme.text } else { theme.text.mix(theme.secondary, 0.4) };
        buffer.text(item, look.font, ink, RECT { left: pad + px(10), top, right: client.right - pad - check, bottom: top + row }, false);
        if chosen {
            buffer.text_centered("\u{E73E}", look.chevron, theme.text, RECT { left: client.right - pad - check, top, right: client.right - pad, bottom: top + row });
        }
    }
    // A list that scrolls shows how far along it is, quietly, at its right edge.
    if menu.items.len() > menu.shown {
        let track = client.bottom - pad * 2;
        let thumb = (track * menu.shown as i32 / menu.items.len() as i32).max(px(16));
        let most = (menu.items.len() - menu.shown) as i32;
        let y = pad + (track - thumb) * menu.top as i32 / most.max(1);
        buffer.fill_round_rect(client.right - px(4), y, px(2), thumb, px(1) as f32, fill.mix(theme.text, 0.25));
    }
}

pub fn add_edit_keys(edit: HWND) {
    unsafe {
        let _ = SetWindowSubclass(edit, Some(edit_keys_proc), EDIT_KEYS_SUBCLASS, 0);
    }
}

/// A multi-line box shows its scroll bar only when its text doesn't fit. Showing or hiding it
/// wraps all the text again, so nothing happens unless it needs to change.
fn sync_scroll_bar(edit: HWND) {
    unsafe {
        let style = GetWindowLongPtrW(edit, GWL_STYLE) as u32;
        if style & ES_MULTILINE as u32 == 0 {
            return;
        }
        let wanted = edit_needs_bar(edit);
        if wanted != (style & WS_VSCROLL.0 != 0) {
            let _ = ShowScrollBar(edit, SB_VERT, wanted);
        }
    }
}

fn edit_needs_bar(edit: HWND) -> bool {
    unsafe {
        let lines = SendMessageW(edit, EM_GETLINECOUNT, None, None).0 as i32;
        let mut client = RECT::default();
        let _ = GetClientRect(edit, &mut client);
        let dc = GetDC(Some(edit));
        let font = HFONT(SendMessageW(edit, WM_GETFONT, None, None).0 as *mut _);
        let previous = SelectObject(dc, font.into());
        let mut metrics = TEXTMETRICW::default();
        let _ = GetTextMetricsW(dc, &mut metrics);
        SelectObject(dc, previous);
        ReleaseDC(Some(edit), dc);
        let fits = client.bottom / metrics.tmHeight.max(1);
        lines > fits
    }
}

pub fn get_text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buffer = vec![0u16; len as usize + 1];
        let copied = GetWindowTextW(hwnd, &mut buffer);
        String::from_utf16_lossy(&buffer[..copied as usize])
    }
}

/// Text from a multi-line control, with Windows line ends turned back into `\n`.
pub fn get_lines(hwnd: HWND) -> String {
    get_text(hwnd).replace("\r\n", "\n")
}

pub fn set_text(hwnd: HWND, text: &str) {
    set_text_only(hwnd, text);
    // A multi-line box doesn't report a change made this way.
    sync_scroll_bar(hwnd);
}

/// For a control that manages its own scroll bar.
pub fn set_text_only(hwnd: HWND, text: &str) {
    let value = wide(&text.replace("\r\n", "\n").replace('\n', "\r\n"));
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(value.as_ptr()));
    }
}

const LABEL_SUBCLASS: usize = 0x4F52_4C42;

/// Paints a label through DirectWrite. Its colours and background come from the parent, as a
/// plain label's would, by asking it with `WM_CTLCOLORSTATIC`.
unsafe extern "system" fn label_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, _data: usize) -> LRESULT {
    unsafe {
        match message {
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut paint);
                let mut client = RECT::default();
                let _ = GetClientRect(hwnd, &mut client);
                if let Some(mut buffer) = Backbuffer::new(client.right.max(1), client.bottom.max(1)) {
                    let parent = GetParent(hwnd).unwrap_or_default();
                    SetTextColor(buffer.dc, COLORREF(0));
                    SetBkColor(buffer.dc, COLORREF(0xFFFFFF));
                    let _ = SendMessageW(parent, WM_CTLCOLORSTATIC, Some(WPARAM(buffer.dc.0 as usize)), Some(LPARAM(hwnd.0 as isize)));
                    let from = |color: COLORREF| crate::gfx::Rgb((color.0 & 0xFF) as u8, ((color.0 >> 8) & 0xFF) as u8, ((color.0 >> 16) & 0xFF) as u8);
                    let (ink, surface) = (from(GetTextColor(buffer.dc)), from(GetBkColor(buffer.dc)));
                    buffer.fill(surface);
                    let font = HFONT(SendMessageW(hwnd, WM_GETFONT, None, None).0 as *mut _);
                    let length = GetWindowTextLengthW(hwnd);
                    let mut units = vec![0u16; length as usize + 1];
                    let copied = GetWindowTextW(hwnd, &mut units);
                    let text = String::from_utf16_lossy(&units[..copied.max(0) as usize]);
                    let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
                    if style & SS_CENTERIMAGE.0 != 0 {
                        buffer.text(&text, font, ink, client, false);
                    } else {
                        buffer.text_wrapped(&text, font, ink, client);
                    }
                    buffer.copy_to_dc(dc);
                }
                let _ = EndPaint(hwnd, &paint);
                LRESULT(0)
            }
            WM_SETTEXT | WM_ENABLE => {
                let result = DefSubclassProc(hwnd, message, wparam, lparam);
                let _ = InvalidateRect(Some(hwnd), None, false);
                result
            }
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(hwnd, Some(label_proc), LABEL_SUBCLASS);
                DefSubclassProc(hwnd, message, wparam, lparam)
            }
            _ => DefSubclassProc(hwnd, message, wparam, lparam),
        }
    }
}

/// How tall this text is at this width, in the control's own font.
pub fn text_height_in(control: HWND, text: &str, width: i32) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let font = HFONT(unsafe { SendMessageW(control, WM_GETFONT, None, None) }.0 as *mut _);
    if let Some(height) = crate::gfx::smooth_wrapped_height(text, font, width) {
        return height;
    }
    let mut units: Vec<u16> = text.encode_utf16().collect();
    let mut rect = RECT { left: 0, top: 0, right: width, bottom: 0 };
    unsafe {
        let dc = GetDC(Some(control));
        let previous = SelectObject(dc, font.into());
        DrawTextW(dc, &mut units, &mut rect, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
        SelectObject(dc, previous);
        ReleaseDC(Some(control), dc);
    }
    rect.bottom
}

/// A message line changes its text without erasing the old one, so it needs asking to redraw.
pub fn set_status(hwnd: HWND, text: &str) {
    set_text(hwnd, text);
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, true);
    }
}

pub fn set_checked(hwnd: HWND, checked: bool) {
    let value = if checked { BST_CHECKED } else { BST_UNCHECKED };
    unsafe {
        SendMessageW(hwnd, BM_SETCHECK, Some(WPARAM(value.0 as usize)), None);
    }
}

pub fn is_checked(hwnd: HWND) -> bool {
    unsafe { SendMessageW(hwnd, BM_GETCHECK, None, None) }.0 == BST_CHECKED.0 as isize
}

pub fn selected(hwnd: HWND) -> usize {
    let value = unsafe { SendMessageW(hwnd, CB_GETCURSEL, None, None) }.0;
    value.max(0) as usize
}

/// Which part of a managed list's row a point is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListPart {
    Body,
    Edit,
    Delete,
}

/// A row's picture: an icon-font glyph, or the first letter of its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tile {
    Glyph(char),
    Letter(char),
}

/// The first letter of a name, as a tile shows it.
pub fn letter_tile(name: &str) -> Tile {
    let letter = name.trim().chars().find(|c| c.is_alphanumeric()).unwrap_or('?');
    Tile::Letter(letter.to_uppercase().next().unwrap_or(letter))
}

#[derive(Clone, Debug, PartialEq)]
pub struct ManagedRow {
    pub tile: Tile,
    pub title: String,
    /// An alias or keyword, shown as a pill. Empty shows none.
    pub pill: String,
    pub detail: String,
    /// A picture drawn in place of the tile, as `ICON_SIZE` square premultiplied BGRA.
    pub picture: Option<Vec<u8>>,
}

/// How wide a row's Delete or Remove is. It has to hold "Press again".
const ROW_ACTION_DIP: i32 = 78;

/// The left and right of the Edit and Delete text buttons in a row this wide.
pub fn managed_buttons(width: i32, dpi: u32) -> ((i32, i32), (i32, i32)) {
    let right = width - scale(8, dpi);
    let delete = (right - scale(ROW_ACTION_DIP, dpi), right);
    let edit = (delete.0 - scale(4, dpi) - scale(48, dpi), delete.0 - scale(4, dpi));
    (edit, delete)
}

/// How wide a row's Remove is.
pub fn row_action_width(dpi: u32) -> i32 {
    scale(ROW_ACTION_DIP, dpi)
}

pub fn managed_part_at(x: i32, width: i32, dpi: u32) -> ListPart {
    let (edit, delete) = managed_buttons(width, dpi);
    if x >= delete.0 && x < delete.1 {
        ListPart::Delete
    } else if x >= edit.0 && x < edit.1 {
        ListPart::Edit
    } else {
        ListPart::Body
    }
}

/// The first press on Delete arms that row. A press on the same row while armed means do it.
pub fn arm_or_confirm(armed: &mut Option<usize>, row: usize) -> bool {
    if *armed == Some(row) {
        *armed = None;
        true
    } else {
        *armed = Some(row);
        false
    }
}

impl Style {
    /// One row of a managed list. `hover` says which part the pointer is over, if it's on this row.
    pub fn draw_managed_row(&self, item: &DRAWITEMSTRUCT, row: &ManagedRow, armed: bool, hover: Option<ListPart>, selected: bool) {
        let (width, height) = (item.rcItem.right - item.rcItem.left, item.rcItem.bottom - item.rcItem.top);
        let Some(mut buffer) = Backbuffer::new(width, height) else { return };
        let theme = &self.theme;
        let px = |value: i32| self.px(value);
        buffer.fill(theme.card);
        let lit = motion::follow_in(item.hwndItem, MOTION_ROWS + item.itemID, if hover.is_some() { 1.0 } else { 0.0 }, motion::row(hover.is_some()), item.hwndItem, item.rcItem);
        if selected || lit > 0.0 {
            let fill = if selected { theme.selection } else { theme.card.mix(theme.selection.mix(theme.card, 0.5), lit) };
            buffer.fill_round_rect(0, px(2), width, height - px(4), px(RADIUS_SELECTION) as f32, fill);
        }
        let size = px(32);
        let (tile_x, tile_y) = (px(8), (height - size) / 2);
        let tile_fill = if selected { theme.keycap_on_selection } else { theme.keycap };
        let tile = RECT { left: tile_x, top: tile_y, right: tile_x + size, bottom: tile_y + size };
        match (&row.picture, row.tile) {
            (Some(picture), _) if picture.len() == crate::indexer::ICON_BYTES => {
                let pixels = crate::gfx::downscale_premultiplied(picture, crate::indexer::ICON_SIZE, size as usize);
                buffer.blit_premultiplied(tile_x, tile_y, size, &pixels);
            }
            (_, Tile::Glyph(glyph)) => {
                buffer.fill_round_rect(tile_x, tile_y, size, size, px(9) as f32, tile_fill);
                buffer.symbol_centered(&glyph.to_string(), self.icon, px(16), false, theme.secondary, tile);
            }
            (_, Tile::Letter(letter)) => {
                buffer.fill_round_rect(tile_x, tile_y, size, size, px(9) as f32, tile_fill);
                buffer.text_centered(&letter.to_string(), self.bold, theme.secondary, tile);
            }
        }
        let (edit, delete) = managed_buttons(width, self.dpi);
        let text_left = tile_x + size + px(12);
        let text_right = edit.0 - px(8);
        let line = height / 2;
        // The title takes what it needs, and the pill follows it if there's room.
        // A long keyword shouldn't cost a row the name that says what it is.
        let pill_width = if row.pill.is_empty() { 0 } else { (buffer.text_width(&row.pill, self.small) + px(14)).min(px(140)) };
        let pill_room = if pill_width > 0 { pill_width + px(8) } else { 0 };
        let title_right = (text_left + buffer.text_width(&row.title, self.font) + px(1)).min(text_right - pill_room).max(text_left + px(40));
        let top_line = RECT { left: text_left, top: line - px(20), right: title_right, bottom: line };
        buffer.text(&row.title, self.font, theme.text, top_line, false);
        if pill_width > 0 {
            let pill_x = title_right + px(8);
            let pill_height = px(18);
            let pill_y = top_line.top + (top_line.bottom - top_line.top - pill_height) / 2;
            let shown_width = pill_width.min(text_right - pill_x);
            if shown_width > px(16) {
                buffer.fill_round_rect(pill_x, pill_y, shown_width, pill_height, px(RADIUS_ROW) as f32, tile_fill);
                let pill_rect = RECT { left: pill_x + px(7), top: pill_y, right: pill_x + shown_width - px(4), bottom: pill_y + pill_height };
                buffer.text(&row.pill, self.small, theme.text, pill_rect, false);
            }
        }
        let bottom_line = RECT { left: text_left, top: line + px(1), right: text_right, bottom: line + px(19) };
        buffer.text(&row.detail, self.small, theme.secondary, bottom_line, false);
        let button = |buffer: &mut Backbuffer, span: (i32, i32), text: &str, ink: crate::gfx::Rgb, on: bool| {
            let (top, tall) = ((height - px(26)) / 2, px(26));
            if on {
                let fill = if selected { theme.keycap_on_selection } else { theme.keycap };
                buffer.fill_round_rect(span.0, top, span.1 - span.0, tall, px(RADIUS_ROW) as f32, fill);
            }
            buffer.text_centered(text, self.small, ink, RECT { left: span.0, top, right: span.1, bottom: top + tall });
        };
        // A row's actions show when it's being pointed at or is what the keyboard acts on.
        // They fade with the row's hover.
        let shown = if armed || selected { 1.0 } else { lit };
        if shown > 0.0 {
            let under = if selected { theme.selection } else { theme.card.mix(theme.selection.mix(theme.card, 0.5), lit) };
            button(&mut buffer, edit, "Edit", under.mix(theme.text, shown), hover == Some(ListPart::Edit));
            if armed {
                self.draw_armed_action(&mut buffer, delete, height);
            } else {
                button(&mut buffer, delete, "Delete", under.mix(theme.secondary, shown), hover == Some(ListPart::Delete));
            }
        }
        buffer.copy_to_dc_at(item.hDC, item.rcItem.left, item.rcItem.top);
    }

    /// A row's action that has been pressed once, and is waiting for a second.
    fn draw_armed_action(&self, buffer: &mut Backbuffer, span: (i32, i32), height: i32) {
        let (top, tall) = ((height - self.px(26)) / 2, self.px(26));
        buffer.fill_round_rect(span.0, top, span.1 - span.0, tall, self.px(RADIUS_ROW) as f32, self.theme.danger);
        buffer.text_centered("Press again", self.small, crate::ui::ink_on(self.theme.danger), RECT { left: span.0, top, right: span.1, bottom: top + tall });
    }

    /// The Remove button on a row drawn elsewhere, which says where it goes.
    pub fn draw_row_remove(&self, buffer: &mut Backbuffer, delete: (i32, i32), height: i32, armed: bool, hover: Option<ListPart>, selected: bool) {
        if armed {
            self.draw_armed_action(buffer, delete, height);
            return;
        }
        if !selected && hover.is_none() {
            return;
        }
        let theme = &self.theme;
        let (top, tall) = ((height - self.px(26)) / 2, self.px(26));
        if hover == Some(ListPart::Delete) {
            let fill = if selected { theme.keycap_on_selection } else { theme.keycap };
            buffer.fill_round_rect(delete.0, top, delete.1 - delete.0, tall, self.px(RADIUS_ROW) as f32, fill);
        }
        buffer.text_centered("Remove", self.small, theme.secondary, RECT { left: delete.0, top, right: delete.1, bottom: top + tall });
    }

    /// What a managed list shows with no rows.
    pub fn paint_empty_list(&self, hwnd: HWND, text: &str) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut client = RECT::default();
            let _ = GetClientRect(hwnd, &mut client);
            if let Some(mut buffer) = Backbuffer::new(client.right, client.bottom) {
                buffer.fill(self.theme.card);
                buffer.text_centered(text, self.font, self.theme.secondary, client);
                buffer.copy_to_dc(dc);
            }
            let _ = EndPaint(hwnd, &ps);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn deleted_from(text: &str, caret: usize) -> usize {
        word_start(&units(text), caret)
    }

    /// Runs a glide from 0 to `end` at `fps` frames a second, and gives every place it was.
    fn glide(end: f32, fps: f32, ease_ms: f32, least: f32) -> Vec<f32> {
        let mut places = vec![0.0f32];
        while *places.last().unwrap() != end && places.len() < 10_000 {
            places.push(glide_step(*places.last().unwrap(), end, 1.0 / fps, ease_ms, least));
        }
        places
    }

    #[test]
    fn a_glide_arrives_without_passing_its_end_or_turning_back() {
        for end in [300.0f32, -300.0, 7.0, 0.4] {
            for fps in [60.0f32, 144.0, 300.0] {
                let places = glide(end, fps, 60.0, 160.0);
                assert_eq!(*places.last().unwrap(), end, "to {end} at {fps}");
                for pair in places.windows(2) {
                    assert!((pair[1] - pair[0]) * end.signum() > 0.0, "turned back: {pair:?}");
                    assert!(pair[1].abs() <= end.abs(), "passed the end: {pair:?}");
                }
            }
        }
    }

    #[test]
    fn a_glide_takes_about_as_long_whatever_the_frame_rate() {
        let seconds = |fps: f32| (glide(300.0, fps, 60.0, 160.0).len() - 1) as f32 / fps;
        let (slow, fast) = (seconds(60.0), seconds(300.0));
        assert!((slow - fast).abs() < 0.03, "{slow} and {fast}");
        assert!(fast < 0.35, "{fast}");
    }

    #[test]
    fn a_glide_starts_fast_and_never_creeps() {
        let places = glide(300.0, 300.0, 60.0, 160.0);
        let steps: Vec<f32> = places.windows(2).map(|pair| pair[1] - pair[0]).collect();
        assert!(steps[0] > 10.0, "{}", steps[0]);
        // Never slower than the least speed, but for the last step, which is whatever is left.
        for step in &steps[..steps.len() - 1] {
            assert!(*step >= 160.0 / 300.0 - 0.001, "{step}");
        }
    }

    #[test]
    fn word_start_takes_one_word_and_the_spaces_after_it() {
        assert_eq!(deleted_from("hello world", 11), 6);
        assert_eq!(deleted_from("hello world   ", 14), 6);
        assert_eq!(deleted_from("hello world", 5), 0);
        assert_eq!(deleted_from("snake_case2", 11), 0);
        assert_eq!(deleted_from("a\tb", 3), 2);
        assert_eq!(deleted_from("a\t", 2), 0);
    }

    #[test]
    fn word_start_stops_where_punctuation_starts_or_ends() {
        assert_eq!(deleted_from("https://github.com", 18), 15);
        assert_eq!(deleted_from("https://github.", 15), 14);
        assert_eq!(deleted_from("https://", 8), 5);
        assert_eq!(deleted_from("wait...", 7), 4);
        assert_eq!(deleted_from("mix !? ", 7), 4);
    }

    #[test]
    fn word_start_treats_a_line_break_as_its_own_step() {
        assert_eq!(deleted_from("one\r\ntwo", 8), 5);
        assert_eq!(deleted_from("one\r\ntwo", 5), 3);
        assert_eq!(deleted_from("one\ntwo", 4), 3);
        assert_eq!(deleted_from("one\r\n   ", 8), 5, "only the spaces, then the break is next");
        assert_eq!(deleted_from("one\r", 4), 3);
    }

    #[test]
    fn word_start_is_safe_at_the_ends_and_keeps_pairs_whole() {
        assert_eq!(deleted_from("", 0), 0);
        assert_eq!(deleted_from("abc", 0), 0);
        assert_eq!(deleted_from("abc", 99), 0);
        assert_eq!(deleted_from("   ", 3), 0);
        let pair = "a \u{1F600}";
        assert_eq!(deleted_from(pair, units(pair).len()), 2, "both halves of the emoji go together");
        assert_eq!(deleted_from("caf\u{E9} x", 6), 5);
        assert_eq!(deleted_from("caf\u{E9}", 4), 0, "accented letters are letters");
    }

    fn picked(text: &str, at: usize) -> String {
        let all = units(text);
        let (start, end) = word_around(&all, at);
        String::from_utf16_lossy(&all[start..end])
    }

    #[test]
    fn a_double_click_picks_the_word_its_in() {
        assert_eq!(picked("hello world", 2), "hello");
        assert_eq!(picked("hello world", 0), "hello");
        assert_eq!(picked("hello world", 8), "world");
        assert_eq!(picked("hello world", 11), "world", "at the end, the word before");
        assert_eq!(picked("hello   world", 6), "   ", "spaces are picked as a run");
        assert_eq!(picked("https://github.com", 10), "github");
        assert_eq!(picked("https://github.com", 6), "://");
        assert_eq!(picked("snake_case2 x", 3), "snake_case2");
    }

    #[test]
    fn a_double_click_stays_on_its_line_and_keeps_pairs_whole() {
        assert_eq!(picked("one\r\ntwo", 3), "one", "at a line's end, the word before");
        assert_eq!(picked("one\r\ntwo", 5), "two");
        assert_eq!(picked("one\r\n\r\ntwo", 5), "", "an empty line has nothing to pick");
        assert_eq!(picked("", 0), "");
        assert_eq!(picked("abc", 99), "abc");
        let pair = "a \u{1F600}\u{1F600} b";
        assert_eq!(picked(pair, 2), "\u{1F600}\u{1F600}");
    }

    #[test]
    fn scroll_stays_within_the_page() {
        assert_eq!(max_scroll(100, 400), 0);
        assert_eq!(max_scroll(1000, 400), 600);
        assert_eq!(clamp_scroll(-5, 1000, 400), 0);
        assert_eq!(clamp_scroll(700, 1000, 400), 600);
        assert_eq!(clamp_scroll(50, 300, 400), 0);
    }

    #[test]
    fn revealing_moves_only_as_far_as_it_has_to() {
        assert_eq!(reveal_scroll(100, 200, 230, 1000, 400, 10), 100, "already showing");
        assert_eq!(reveal_scroll(100, 90, 120, 1000, 400, 10), 80, "above");
        assert_eq!(reveal_scroll(100, 480, 510, 1000, 400, 10), 120, "below");
        assert_eq!(reveal_scroll(0, 500, 1000, 1000, 400, 10), 490, "taller than the view shows its top");
        assert_eq!(reveal_scroll(600, 5, 20, 1000, 400, 10), 0, "never past the start");
        assert_eq!(reveal_scroll(0, 980, 995, 1000, 400, 10), 600, "never past the end");
    }

    #[test]
    fn the_thumb_shows_only_when_needed_and_tracks_the_page() {
        assert_eq!(thumb_geometry(0, 400, 400, 4, 24), None);
        assert_eq!(thumb_geometry(0, 300, 400, 4, 24), None);
        let (top, height) = thumb_geometry(0, 800, 400, 4, 24).unwrap();
        assert_eq!((top, height), (4, 196));
        let (top, height) = thumb_geometry(400, 800, 400, 4, 24).unwrap();
        assert_eq!(top + height, 396, "reaches the end of its track");
        let (_, short) = thumb_geometry(0, 100_000, 400, 4, 24).unwrap();
        assert_eq!(short, 24, "never too small to grab");
    }

    #[test]
    fn dragging_the_thumb_gives_back_the_scroll_position() {
        for scroll in [0, 1, 100, 250, 399, 400] {
            let (top, _) = thumb_geometry(scroll, 800, 400, 4, 24).unwrap();
            let back = scroll_for_thumb(top, 800, 400, 4, 24);
            assert!((back - scroll).abs() <= 2, "{scroll} came back as {back}");
        }
        assert_eq!(scroll_for_thumb(-50, 800, 400, 4, 24), 0);
        assert_eq!(scroll_for_thumb(5000, 800, 400, 4, 24), 400);
        assert_eq!(scroll_for_thumb(10, 400, 400, 4, 24), 0, "nothing to scroll");
    }

    #[test]
    fn a_wheel_notch_follows_the_windows_setting() {
        let mut rest = 0;
        assert_eq!(wheel_pixels(120, 3, 20, &mut rest), 60);
        assert_eq!(wheel_pixels(-120, 3, 20, &mut rest), -60);
        assert_eq!(wheel_pixels(30, 3, 20, &mut rest), 15, "fine-grained wheels move a little");
        assert_eq!((wheel_pixels(1, 1, 20, &mut rest), wheel_pixels(5, 1, 20, &mut rest)), (0, 1), "slow strokes add up");
        let mut rest = 0;
        assert_eq!(wheel_pixels(120, 0, 20, &mut rest), 0, "a wheel set to scroll nothing scrolls nothing");
    }

    #[test]
    fn a_wheel_notch_is_never_more_than_a_screen() {
        assert_eq!(wheel_notch(0, 40, 600), None, "set to scroll nothing");
        assert_eq!(wheel_notch(3, 40, 600), Some((3, 40)));
        assert_eq!(wheel_notch(u32::MAX, 40, 600), Some((1, 560)), "a screen at a time, less a line");
        assert_eq!(wheel_notch(30, 40, 600), Some((1, 560)), "thirty lines are more than shows");
        assert_eq!(wheel_notch(14, 40, 600), Some((1, 560)), "and so are exactly as many as show");
        assert_eq!(wheel_notch(13, 40, 600), Some((13, 40)));
        assert_eq!(wheel_notch(3, 40, 100), Some((1, 60)), "a short window");
        assert_eq!(wheel_notch(3, 40, 30), Some((1, 40)), "one shorter than a line still moves by a line");
    }

    #[test]
    fn a_row_knows_its_edit_and_delete_buttons() {
        let width = 600;
        let (edit, delete) = managed_buttons(width, 96);
        assert_eq!(delete.1, 592);
        assert!(edit.1 <= delete.0);
        assert_eq!(managed_part_at(delete.0, width, 96), ListPart::Delete);
        assert_eq!(managed_part_at(delete.1 - 1, width, 96), ListPart::Delete);
        assert_eq!(managed_part_at(edit.0, width, 96), ListPart::Edit);
        assert_eq!(managed_part_at(edit.0 - 1, width, 96), ListPart::Body);
        assert_eq!(managed_part_at(delete.1, width, 96), ListPart::Body);
        assert_eq!(managed_part_at(0, width, 96), ListPart::Body);
        // Twice the pixels at twice the DPI.
        let (_, wide_delete) = managed_buttons(width * 2, 192);
        assert_eq!(wide_delete.1 - wide_delete.0, (delete.1 - delete.0) * 2);
    }

    #[test]
    fn delete_needs_two_presses_on_the_same_row() {
        let mut armed = None;
        assert!(!arm_or_confirm(&mut armed, 2));
        assert_eq!(armed, Some(2));
        assert!(!arm_or_confirm(&mut armed, 3), "another row only moves the arming");
        assert_eq!(armed, Some(3));
        assert!(arm_or_confirm(&mut armed, 3));
        assert_eq!(armed, None);
    }

    #[test]
    fn a_tile_shows_the_first_letter_it_can() {
        assert_eq!(letter_tile("github"), Tile::Letter('G'));
        assert_eq!(letter_tile("  (docs)"), Tile::Letter('D'));
        assert_eq!(letter_tile("..."), Tile::Letter('?'));
    }
}
