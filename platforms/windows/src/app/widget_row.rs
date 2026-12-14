//! The row of cards under the search box: when it shows, what feeds it, and its keys, clicks and
//! menus. What the cards are is in `crate::widgets`, and how they're drawn in `ui/widget_row.rs`.
//!
//! The row is part of the home search. Up from the top of the list moves the keys onto it, and
//! Down moves them back. While they're on a card, Enter, Space and Ctrl+K are the card's. Typing
//! anything is a search as always, and the row steps aside for its results.

use super::*;
use crate::media::Command;
use crate::widgets::{Act, Button, MENU_TITLE, NOTES_KEPT, Note, Pointed, glyph};
use orbit_core::builtin_ext::BuiltinExt;
use orbit_core::widgets::{self as row, WidgetKind};

/// The fewest rows the list keeps under the cards. A launcher set shorter than that shows none.
const ROWS_LEFT: usize = 3;

impl App {
    /// Whether the cards are under the search box: on the home search with nothing typed, when
    /// there are cards on the row and room for a list under them. Behind a menu over that, too.
    pub fn widgets_shown(&self) -> bool {
        let launcher = &self.settings.launcher;
        if !launcher.show_widgets || launcher.widgets.is_empty() {
            return false;
        }
        let (scope, typed) = match &self.menu {
            Some(menu) => (&menu.behind.scope, menu.behind.query.as_str()),
            None => (&self.view.scope, self.view.last_query.as_deref().unwrap_or("")),
        };
        *scope == Scope::Root && typed.trim().is_empty() && self.full_rows() - usize::from(self.tabs_shown()) >= ui::WIDGETS_ROWS as usize + ROWS_LEFT
    }

    /// The card the keys are on, if they're on the row and no menu is open over it.
    pub(super) fn widget_focus(&self) -> Option<usize> {
        if self.menu.is_some() || !self.widgets_shown() {
            return None;
        }
        self.widgets.focus.filter(|at| *at < self.settings.launcher.widgets.len())
    }

    /// The card the pointer is over, and the button on it, if it's pointing at one now.
    pub fn pointed_widget(&self) -> Option<Pointed> {
        if self.widgets.preview_pointed.is_some() {
            return self.widgets.preview_pointed;
        }
        if !self.pointing || !self.visible || self.menu.is_some() {
            return None;
        }
        let mut point = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut point);
            let _ = ScreenToClient(self.main, &mut point);
        }
        let margin = ui::frame_margin(self.dpi);
        self.widgets.at(point.x - margin, point.y - margin)
    }

    /// Which card a point in the launcher is on. None with a menu open, which is in front of them.
    pub(super) fn widget_under(&self, x: i32, y: i32) -> Option<Pointed> {
        if self.menu.is_some() || !self.widgets_shown() {
            return None;
        }
        self.widgets.at(x, y)
    }

    /// The list was made again: whether the row is showing now, and what it needs if it has just
    /// come into view.
    pub(super) fn sync_widgets(&mut self) {
        let shown = self.widgets_shown();
        if !shown && self.menu.is_none() {
            self.widgets.focus = None;
        }
        if shown && self.visible && !self.widgets.was_shown {
            self.refresh_widgets();
        }
        self.widgets.was_shown = shown && self.visible;
    }

    /// Asks for what the cards show: the forecast if the last one is old, the latest notes, and
    /// what's playing. Only ever with the launcher open and the row in view. A preview shows
    /// made-up things and asks for nothing.
    pub(super) fn refresh_widgets(&mut self) {
        if self.previewing {
            return;
        }
        let cards = &self.settings.launcher.widgets;
        let (weather, notes, playing) = (row::has(cards, WidgetKind::Weather), row::has(cards, WidgetKind::Notes), row::has(cards, WidgetKind::NowPlaying));
        if weather && self.settings.fetch_weather {
            let known = self.settings.weather_place.clone();
            self.weather.look_up("", known.as_ref(), crate::weather::uses_fahrenheit(), self.send, WM_ORBIT_WEATHER);
        }
        if notes {
            self.worker.send(Req::WidgetNotes { limit: NOTES_KEPT });
        }
        if playing {
            self.ask_media(None);
        }
    }

    /// Starts listening for what's playing, and passes `command` on if there is one. Play and
    /// pause show on the card at once, before the app has answered.
    fn ask_media(&mut self, command: Option<Command>) {
        if self.previewing {
            return;
        }
        if self.widgets.media.ask(command, ui::widget_row::art_size(self.dpi), self.send, WM_ORBIT_MEDIA) {
            self.redraw();
        }
    }

    /// What's playing was read.
    pub(super) fn on_media(&mut self) {
        if self.widgets.media.arrived() && self.visible && self.widgets_shown() {
            self.redraw();
        }
    }

    /// The latest notes arrived for the Notes card.
    pub(super) fn on_widget_notes(&mut self, notes: Vec<orbit_data::NoteSummary>) {
        let notes: Vec<Note> = notes.into_iter().map(|note| Note { id: note.id, title: note.title, preview: note.preview }).collect();
        if notes != self.widgets.notes {
            self.widgets.notes = notes;
            if self.visible && self.widgets_shown() {
                self.redraw();
            }
        }
    }

    /// How long until the Timer card's time changes, in milliseconds, while it's in view with
    /// something running.
    pub(super) fn widget_clock_wait(&self) -> Option<u32> {
        if !self.widgets_shown() || !row::has(&self.settings.launcher.widgets, WidgetKind::Timer) {
            return None;
        }
        match self.countdown.as_ref() {
            Some(timer) => timer.running().then(|| timer.remaining().subsec_millis()),
            None => self.stopwatch.running().then(|| 1000 - self.stopwatch.elapsed().subsec_millis()),
        }
    }

    // --- Keys -----------------------------------------------------------------------------

    /// Whether the list's choice is its first, so Up has nowhere to go but onto the cards.
    fn list_at_top(&self) -> bool {
        self.view.rows.iter().take(self.view.selected).all(|row| row.is_header())
    }

    fn focus_widget(&mut self, to: Option<usize>) {
        if let Some(at) = to {
            self.widgets.last_focus = at;
        }
        self.widgets.focus = to;
        self.redraw();
    }

    /// A key, while the row is showing. None leaves it to the launcher.
    pub(super) fn on_widget_key(&mut self, vk: u16, ctrl: bool) -> Option<bool> {
        if self.menu.is_some() || !self.widgets_shown() {
            return None;
        }
        let count = self.settings.launcher.widgets.len();
        let (shift, alt) = unsafe { (GetKeyState(0x10) < 0, GetKeyState(0x12) < 0) };
        let Some(at) = self.widget_focus() else {
            // Up from the top of the list goes onto the cards, to the one last used.
            if vk == VK_UP.0 && !ctrl && !shift && !alt && self.list_at_top() {
                self.focus_widget(Some(self.widgets.last_focus.min(count - 1)));
                return Some(true);
            }
            return None;
        };
        let kind = self.settings.launcher.widgets[at].kind;
        match vk {
            v if (v == VK_LEFT.0 || v == VK_RIGHT.0) && ctrl && alt => self.widget_act(Act::Move(kind, if v == VK_LEFT.0 { -1 } else { 1 })),
            v if v == VK_LEFT.0 && !ctrl => self.focus_widget(Some(at.saturating_sub(1))),
            v if v == VK_RIGHT.0 && !ctrl => self.focus_widget(Some((at + 1).min(count - 1))),
            v if v == VK_DOWN.0 || v == VK_NEXT.0 => self.focus_widget(None),
            // There's nothing above the cards.
            v if v == VK_UP.0 || v == VK_PRIOR.0 => {}
            // Held down, Enter and Space are still one press: the music isn't played and paused
            // for as long as the key is down.
            v if (v == VK_RETURN.0 || (v == 0x20 && !ctrl)) && super::KEY_HELD.load(Ordering::Relaxed) => {}
            v if v == VK_RETURN.0 => self.widget_act(Act::Open(kind)),
            0x20 if !ctrl => self.widget_space(kind),
            v if v == VK_TAB.0 && !ctrl => self.open_widget_menu(at),
            0x4B if ctrl => self.open_widget_menu(at),
            // Ctrl with plus or minus, on the main keys or the number pad.
            0xBB | 0x6B if ctrl => self.widget_act(Act::Resize(kind, true)),
            0xBD | 0x6D if ctrl => self.widget_act(Act::Resize(kind, false)),
            0x44 if ctrl && !shift => self.widget_act(Act::Remove(kind)),
            _ => return None,
        }
        Some(true)
    }

    /// Space on a card: play or pause what's playing, or the timer.
    fn widget_space(&mut self, kind: WidgetKind) {
        match kind {
            WidgetKind::NowPlaying => self.widget_act(Act::Media(Command::Toggle)),
            WidgetKind::Timer => {
                if let Some(op) = self.timer_space() {
                    self.execute(op);
                }
            }
            WidgetKind::Weather | WidgetKind::Notes => {}
        }
    }

    /// Whether Enter on the Now Playing card opens the Spotlight extension's search.
    fn finds_music(&self) -> bool {
        crate::widgets::finds_music(BuiltinExt::Spotlight.is_on(&self.settings), self.widgets.media.now.as_ref().map(|playing| playing.app.as_str()))
    }

    /// What Space does to the timer or stopwatch as it is now, and what the footer calls it.
    fn timer_space(&self) -> Option<Op> {
        match self.countdown.as_ref() {
            Some(timer) if timer.done => None,
            Some(timer) if timer.running() => Some(Op::TimerPause),
            Some(_) => Some(Op::TimerResume),
            None if self.stopwatch.running() => Some(Op::StopwatchPause),
            None if !self.stopwatch.is_reset() => Some(Op::StopwatchStart),
            None => None,
        }
    }

    /// What the footer says the keys do, with them on this card.
    pub fn widget_hints(&self, at: usize) -> Vec<(&'static str, &'static str)> {
        let Some(slot) = self.settings.launcher.widgets.get(at) else { return Vec::new() };
        let mut hints = Vec::with_capacity(3);
        match slot.kind {
            WidgetKind::Weather => hints.push(("Enter", "Open")),
            WidgetKind::NowPlaying => {
                let toggle = self.widgets.media.now.as_ref().map(|playing| if playing.playing { "Pause" } else { "Play" });
                match toggle {
                    Some(toggle) => hints.push(("Enter", toggle)),
                    None if self.finds_music() => hints.push(("Enter", "Find music")),
                    None => {}
                }
            }
            WidgetKind::Timer => {
                hints.push(("Enter", "Open"));
                match self.timer_space() {
                    Some(Op::TimerPause | Op::StopwatchPause) => hints.push(("Space", "Pause")),
                    Some(_) => hints.push(("Space", "Resume")),
                    None => {}
                }
            }
            WidgetKind::Notes => hints.push(("Enter", if self.widgets.notes.is_empty() { "New note" } else { "Open note" })),
        }
        hints.push(("Ctrl+K", "Actions"));
        hints
    }

    // --- Clicks ---------------------------------------------------------------------------

    /// A click on a card. A button on it acts at once. The card itself follows the setting for
    /// clicking a result: one click moves the keys onto it and a double click opens it, or one
    /// click opens it. The right button opens its menu.
    pub(super) fn on_widget_click(&mut self, (card, button): Pointed, right: bool) {
        let Some(slot) = self.settings.launcher.widgets.get(card).copied() else { return };
        unsafe {
            let _ = SetFocus(Some(self.edit));
        }
        if right {
            self.open_widget_menu(card);
            return;
        }
        if let Some(button) = button {
            let command = match button {
                Button::Previous => Command::Previous,
                Button::PlayPause => Command::Toggle,
                Button::Next => Command::Next,
            };
            self.widget_act(Act::Media(command));
            return;
        }
        self.widgets.last_focus = card;
        self.widgets.focus = Some(card);
        let select_first = self.settings.launcher.click == orbit_core::settings::ClickMode::Select;
        if select_first && !self.double_press {
            self.redraw();
        } else {
            self.widget_act(Act::Open(slot.kind));
        }
    }

    // --- What a card does -----------------------------------------------------------------

    /// Does something to a card, from a key, a click or a menu.
    pub(super) fn widget_act(&mut self, act: Act) {
        // The menu that chooses the cards stays open, so several can be chosen in one go.
        let choosing = matches!(&self.view.scope, Scope::Actions { of } if of == MENU_TITLE).then_some(self.view.selected);
        self.leave_menu();
        let at = |cards: &[row::WidgetSlot], kind: WidgetKind| cards.iter().position(|slot| slot.kind == kind);
        let cards = &mut self.settings.launcher.widgets;
        let changed = match act {
            Act::Open(kind) => {
                self.open_widget(kind);
                return;
            }
            Act::Media(command) => {
                self.ask_media(Some(command));
                false
            }
            Act::FindMusic => {
                self.open_extension_command(BuiltinExt::Spotlight.id(), "play");
                return;
            }
            Act::Add(kind) => {
                let added = row::add(cards, kind);
                self.settings.launcher.show_widgets |= added;
                added
            }
            Act::Remove(kind) => {
                let removed = row::remove(cards, kind);
                let left = cards.len();
                if removed && kind == WidgetKind::NowPlaying {
                    self.widgets.media.forget();
                }
                if removed {
                    self.widgets.focus = self.widgets.focus.filter(|_| left > 0).map(|focus| focus.min(left - 1));
                    self.widgets.last_focus = self.widgets.last_focus.min(left.saturating_sub(1));
                }
                removed
            }
            Act::Move(kind, by) => match at(cards, kind).and_then(|from| row::shift(cards, from, by).map(|to| (from, to))) {
                Some((from, to)) => {
                    // The keys go with the card they were on.
                    if self.widgets.focus == Some(from) {
                        self.widgets.focus = Some(to);
                        self.widgets.last_focus = to;
                    }
                    true
                }
                None => false,
            },
            Act::Resize(kind, wider) => at(cards, kind).is_some_and(|from| row::resize(cards, from, wider)),
        };
        if changed {
            self.save_settings();
            crate::settings_win::widgets_changed(&self.settings.launcher.widgets, self.settings.launcher.show_widgets);
            // The list is two rows shorter with the cards over it, and as long as ever without.
            self.refresh_results();
            if matches!(act, Act::Add(_)) && self.visible && self.widgets_shown() {
                self.refresh_widgets();
            }
        }
        if let Some(selected) = choosing {
            self.open_widgets_menu();
            self.view.select(selected);
            self.after_selection_change();
        }
        self.redraw();
    }

    /// Enter on a card: the weather's page, play or pause, the timer's page, or the newest note.
    fn open_widget(&mut self, kind: WidgetKind) {
        match kind {
            WidgetKind::Weather => self.perform_builtin(Builtin::Weather),
            WidgetKind::NowPlaying => {
                if self.widgets.media.now.is_some() {
                    self.widget_act(Act::Media(Command::Toggle));
                } else if self.finds_music() {
                    self.widget_act(Act::FindMusic);
                }
            }
            WidgetKind::Timer => {
                let stopwatch = self.countdown.is_none() && !self.stopwatch.is_reset();
                self.perform_builtin(if stopwatch { Builtin::Stopwatch } else { Builtin::Timer });
            }
            WidgetKind::Notes => match self.widgets.notes.first() {
                Some(note) => self.execute(Op::NoteOpen(note.id)),
                None => self.execute(Op::NewNote),
            },
        }
    }

    // --- Menus ----------------------------------------------------------------------------

    /// A card's own menu: what it can do, then moving and sizing it, then taking it away.
    pub(super) fn open_widget_menu(&mut self, at: usize) {
        let cards = self.settings.launcher.widgets.clone();
        let Some(kind) = cards.get(at).map(|slot| slot.kind) else { return };
        self.widgets.focus = Some(at);
        self.widgets.last_focus = at;
        let act = |title: &str, symbol: char, act: Act| Row::op(title, "", symbol, Op::Widget(act));
        let mut rows = Vec::new();
        match kind {
            WidgetKind::Weather => rows.push(act("Open Weather", glyph(kind), Act::Open(kind))),
            WidgetKind::NowPlaying => {
                match &self.widgets.media.now {
                    Some(playing) => {
                        let (title, symbol) = if playing.playing { ("Pause", GLYPH_PAUSE) } else { ("Play", GLYPH_PLAY) };
                        rows.push(act(title, symbol, Act::Media(Command::Toggle)));
                        if playing.can_next {
                            rows.push(act("Next track", GLYPH_NEXT, Act::Media(Command::Next)));
                        }
                        if playing.can_previous {
                            rows.push(act("Previous track", GLYPH_PREVIOUS, Act::Media(Command::Previous)));
                        }
                    }
                    None => rows.push(Row::info("Nothing playing", "", glyph(kind))),
                }
                if BuiltinExt::Spotlight.is_on(&self.settings) {
                    // The Spotlight extension, a step away: what only it can do when the music
                    // is Spotlight's, and its search always.
                    if self.widgets.media.now.as_ref().is_some_and(|playing| crate::widgets::is_spotlights(&playing.app)) {
                        rows.push(Row::op("Like This Song", "", GLYPH_HEART, Op::RunBuiltin(Builtin::SpotlightLike)));
                        rows.push(Row::op("Toggle Shuffle", "", GLYPH_SWAP, Op::RunBuiltin(Builtin::SpotlightShuffle)));
                    }
                    rows.push(act("Play on Spotlight", GLYPH_SEARCH, Act::FindMusic));
                }
            }
            WidgetKind::Timer => {
                match self.countdown.as_ref() {
                    Some(timer) if timer.done => rows.push(Row::op("Clear the timer", "", GLYPH_END_TASK, Op::TimerCancel)),
                    Some(timer) => {
                        rows.push(if timer.running() { Row::op("Pause the timer", "", GLYPH_PAUSE, Op::TimerPause) } else { Row::op("Resume the timer", "", GLYPH_PLAY, Op::TimerResume) });
                        rows.push(Row::op("Cancel the timer", "", GLYPH_END_TASK, Op::TimerCancel));
                    }
                    None => {}
                }
                if self.stopwatch.running() {
                    rows.push(Row::op("Pause the stopwatch", "", GLYPH_PAUSE, Op::StopwatchPause));
                } else if !self.stopwatch.is_reset() {
                    rows.push(Row::op("Resume the stopwatch", "", GLYPH_PLAY, Op::StopwatchStart));
                    rows.push(Row::op("Reset the stopwatch", "", GLYPH_RESET, Op::StopwatchReset));
                }
                rows.push(Row::op("Open Timer", "", GLYPH_TIMER, Op::RunBuiltin(Builtin::Timer)));
                rows.push(Row::op("Open Stopwatch", "", GLYPH_STOPWATCH, Op::RunBuiltin(Builtin::Stopwatch)));
            }
            WidgetKind::Notes => {
                for note in self.widgets.notes.iter().take(NOTES_KEPT) {
                    let title = if note.title.trim().is_empty() { "Untitled" } else { note.title.as_str() };
                    rows.push(Row::op(title, "", GLYPH_NOTE, Op::NoteOpen(note.id)));
                }
                rows.push(Row::op("New note", "", GLYPH_ADD, Op::NewNote));
                rows.push(Row::op("Search notes", "", GLYPH_SEARCH, Op::RunBuiltin(Builtin::SearchNotes)));
            }
        }
        // Only the ways it can go: a card at the left end doesn't offer to move left.
        if at > 0 {
            rows.push(act("Move left", GLYPH_BACK, Act::Move(kind, -1)).with_keys("Ctrl+Alt+Left").kept());
        }
        if at + 1 < cards.len() {
            rows.push(act("Move right", GLYPH_FORWARD, Act::Move(kind, 1)).with_keys("Ctrl+Alt+Right").kept());
        }
        if row::resize(&mut cards.clone(), at, true) {
            rows.push(act("Make wider", GLYPH_ADD, Act::Resize(kind, true)).with_keys("Ctrl+=").kept());
        }
        if row::resize(&mut cards.clone(), at, false) {
            rows.push(act("Make narrower", GLYPH_LESS, Act::Resize(kind, false)).with_keys("Ctrl+-").kept());
        }
        rows.push(act("Remove from the row", GLYPH_DELETE, Act::Remove(kind)).with_keys("Ctrl+D").away());
        rows.push(Row::op("Manage widgets", "", GLYPH_SETTINGS, Op::RunBuiltin(Builtin::ManageWidgets)).away());
        rows.push(Row::op("Hide widgets", "", GLYPH_HIDE, Op::RunBuiltin(Builtin::ToggleWidgets)).away());
        self.open_menu(MenuSide::Right, kind.title().to_string(), crate::rows::in_groups(rows));
    }

    /// The menu that chooses the cards: each one there is, to put on the row or take off it.
    pub(super) fn open_widgets_menu(&mut self) {
        let cards = &self.settings.launcher.widgets;
        let mut rows: Vec<Row> = WidgetKind::ALL
            .into_iter()
            .map(|kind| if row::has(cards, kind) { Row::op(kind.title(), "On the row", glyph(kind), Op::Widget(Act::Remove(kind))) } else { Row::op(kind.title(), "", glyph(kind), Op::Widget(Act::Add(kind))) })
            .collect();
        if !cards.is_empty() {
            let title = if self.settings.launcher.show_widgets { "Hide widgets" } else { "Show widgets" };
            rows.push(Row::op(title, "", GLYPH_HIDE, Op::RunBuiltin(Builtin::ToggleWidgets)).away());
        }
        self.open_menu(MenuSide::Right, MENU_TITLE.to_string(), crate::rows::in_groups(rows));
    }

    /// Back on the home search with nothing typed, where the cards are, opening the launcher if
    /// it's closed.
    fn go_home(&mut self, t0: i64) {
        self.leave_menu();
        if !self.visible {
            self.show(Scope::Root, "command", t0);
        }
        if self.view.scope != Scope::Root || !self.view.stack.is_empty() || !self.read_query().is_empty() {
            self.view.stack.clear();
            self.status = None;
            self.ext_before_view = self.ext_requests;
            self.set_scope(Scope::Root, false);
        }
    }

    /// "Manage Widgets": the home search, with the menu that chooses the cards open over it.
    pub(super) fn manage_widgets(&mut self, t0: i64) {
        self.go_home(t0);
        self.open_widgets_menu();
        self.redraw();
    }

    /// "Show or Hide Widgets". With no cards yet there's nothing to show, so it offers them.
    pub(super) fn toggle_widgets(&mut self, t0: i64) {
        if self.settings.launcher.widgets.is_empty() {
            self.settings.launcher.show_widgets = true;
            self.manage_widgets(t0);
            return;
        }
        self.settings.launcher.show_widgets = !self.settings.launcher.show_widgets;
        self.save_settings();
        crate::settings_win::widgets_changed(&self.settings.launcher.widgets, self.settings.launcher.show_widgets);
        self.go_home(t0);
        self.refresh_results();
        self.redraw();
    }

    // --- Previews -------------------------------------------------------------------------

    /// For a preview: a row of cards showing made-up things, as "widgets" for all four, or
    /// "widgets:weather=8,timer=4" for some of them at given widths (weather, playing, timer,
    /// notes). After a "?", joined by "&": "focus=1" puts the keys on a card, "hover=2" the
    /// pointer, "menu" opens that card's menu, "manage" the menu that chooses them, "tabs" shows
    /// the tabs too, and "idle" draws the cards with nothing to show.
    pub(super) fn preview_widgets(&mut self, spec: &str) {
        let (named, options) = spec.split_once('?').unwrap_or((spec, ""));
        let options: Vec<&str> = options.split('&').collect();
        let number = |name: &str| options.iter().find_map(|option| option.strip_prefix(name)).and_then(|value| value.parse::<usize>().ok());
        let named = named.split_once(':').map_or("weather,playing,timer,notes", |(_, list)| list);
        let mut cards = Vec::new();
        let mut spans = Vec::new();
        for part in named.split(',') {
            let (name, span) = part.split_once('=').unwrap_or((part, ""));
            let kind = match name {
                "weather" => WidgetKind::Weather,
                "playing" => WidgetKind::NowPlaying,
                "timer" => WidgetKind::Timer,
                "notes" => WidgetKind::Notes,
                _ => continue,
            };
            if row::add(&mut cards, kind) {
                spans.push(span.parse::<u8>().ok());
            }
        }
        if spans.iter().all(Option::is_some) {
            cards.iter_mut().zip(&spans).for_each(|(slot, span)| slot.span = span.unwrap_or(slot.span));
            row::tidy(&mut cards);
        }
        self.settings.launcher.widgets = cards;
        self.settings.launcher.show_widgets = true;
        self.settings.launcher.scope_tabs = options.contains(&"tabs");
        if options.contains(&"player") {
            // With the Spotlight extension on, and its music the music that's playing.
            BuiltinExt::Spotlight.set_on(&mut self.settings, true);
        }
        if options.contains(&"idle") {
            self.settings.weather_place = None;
        } else {
            self.weather.place = Some(orbit_core::weather::Place { name: "London".into(), region: "England, United Kingdom".into(), latitude: 51.51, longitude: -0.13 });
            self.weather.forecast = Some(crate::widgets::sample_forecast());
            self.countdown = Some(crate::clock::Countdown::with_left(1500, 754));
            let app = if options.contains(&"player") { BuiltinExt::Spotlight.name() } else { "Music" };
            let playing = crate::media::Playing { title: "Low Tide".into(), artist: "Harbour Lights".into(), app: app.into(), playing: true, can_next: true, can_previous: true };
            self.widgets.media.pretend(Some(playing), Some(crate::widgets::sample_art(ui::widget_row::art_size(self.dpi))));
            let note = |id: i64, title: &str, preview: &str| Note { id, title: title.into(), preview: preview.into() };
            self.widgets.notes = vec![
                note(1, "Release checklist", "Tag, build, test the installer"),
                note(2, "Ideas for the weekend", "Walk the coast path, then lunch"),
                note(3, "Reading list", "Three books, one long article"),
            ];
        }
        self.refresh_results();
        self.widgets.focus = number("focus=");
        self.widgets.preview_pointed = number("hover=").map(|card| (card, None));
        if options.contains(&"menu") {
            self.open_widget_menu(self.widgets.focus.unwrap_or(0));
        } else if options.contains(&"manage") {
            self.open_widgets_menu();
        }
    }
}
