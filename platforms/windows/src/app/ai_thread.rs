//! The launcher's side of the AI thread: getting into it with Tab, asking, and moving through it.
//! The chat itself is `crate::ai`'s, and how it's drawn is in `crate::ui::ai_thread`.
//!
//! The thread isn't a list, but one row stands behind it, so that Enter, Ctrl+K and the footer
//! work as they do everywhere else: the row's actions are whatever fits just now. `crate::ai`
//! says which they are. Everything an action does is done here at once, on the launcher's own
//! thread, except an answer, which is written into the chat as it arrives. Each time more of it
//! has come, `WM_ORBIT_AI` says so and the thread is drawn again.

use super::*;
use crate::ui::ai_thread::Drawn;
use orbit_core::builtin_ext::BuiltinExt;
use orbit_core::extension::Message;

/// What the launcher keeps about the thread it's showing.
#[derive(Default)]
pub struct AiView {
    /// The chat as last read, which is what's drawn.
    pub thread: crate::ai::Thread,
    /// Where the user scrolled it to. `None` follows the newest question.
    pub scroll: Option<i32>,
    /// Where it was last drawn.
    pub drawn: Drawn,
    /// What the wheel has turned that hasn't yet come to a whole pixel.
    wheel_rest: i32,
    /// A question typed before the list of models was opened, to put back afterwards.
    parked: Option<String>,
    /// The request for the list of models that's still wanted, if one is on its way. Its own,
    /// since another extension run by a hotkey meanwhile takes the launcher's waiting mark.
    pub(super) listing: Option<u64>,
}

impl App {
    fn ai_scope(&self) -> bool {
        matches!(&self.view.scope, Scope::Extension { ext, .. } if ext == BuiltinExt::Ai.id())
    }

    /// The thread is what's showing, with no menu over it.
    fn ai_thread_showing(&self) -> bool {
        self.menu.is_none() && ui::is_thread(&self.view.scope, &self.view.rows)
    }

    /// The rows for what's typed: the thread's one row, the models to choose from, or how to set
    /// AI up. Nothing is asked online, so they're there at once.
    fn ai_rows(&mut self, query: &str) -> Vec<Row> {
        let ai = BuiltinExt::Ai;
        let said = if self.previewing { crate::providers::preview(ai, "ask", 0, query, "", &self.dir) } else { crate::ai::search(0, query) };
        let Message::Items { items, empty, .. } = said else { return Vec::new() };
        let mut rows = self.extension_rows(ai.id(), None, "ask", items);
        for row in &mut rows {
            // Enter does nothing while an answer is on its way, or before there's anything to do.
            if matches!(&row.source, RowSource::Extension { item, .. } if item == "thread:wait" || item == "thread:empty") {
                row.primary = None;
            }
        }
        if rows.is_empty() {
            rows.push(Row::info(empty.unwrap_or_else(|| "Nothing found".into()), "", GLYPH_INFO));
        }
        rows
    }

    /// Shows AI for what's typed.
    pub(super) fn show_ai(&mut self, query: &str) {
        self.view.rows = self.ai_rows(query);
        self.view.select(self.view.selected);
        self.ai.thread = crate::ai::thread();
    }

    /// More of an answer has arrived, or it has ended.
    pub(super) fn on_ai(&mut self) {
        if !self.visible {
            return;
        }
        if self.menu.is_none() && self.ai_scope() {
            let query = self.read_query();
            self.show_ai(&query);
            self.redraw();
            return;
        }
        // Behind its menu, the thread goes on being written, and its row is kept up to date for
        // when the menu closes.
        let behind = self.menu.as_ref().filter(|menu| ui::is_thread(&menu.behind.scope, &menu.behind.rows)).map(|menu| menu.behind.query.clone());
        if let Some(query) = behind {
            let rows = self.ai_rows(&query);
            if let Some(menu) = &mut self.menu {
                menu.behind.rows = rows;
            }
            self.ai.thread = crate::ai::thread();
            self.redraw();
        }
    }

    /// Tab in the empty home search goes to AI. Says whether it did.
    pub(super) fn tab_to_ai(&mut self) -> bool {
        if !self.tab_asks_ai() {
            return false;
        }
        self.open_extension_command(BuiltinExt::Ai.id(), "ask");
        true
    }

    /// Whether Tab would go to AI just now: on the home search, with nothing typed and the keys
    /// not on a card, while the extension is on.
    pub fn tab_asks_ai(&self) -> bool {
        self.menu.is_none() && self.view.scope == Scope::Root && self.widget_focus().is_none() && BuiltinExt::Ai.is_on(&self.settings) && self.view.last_query.as_deref().unwrap_or("").is_empty()
    }

    /// Opening AI starts from its thread, scrolled to the newest question.
    pub(super) fn enter_ai(&mut self) {
        crate::ai::leave_models();
        self.ai.listing = None;
        self.ai.scroll = None;
        self.ai.parked = None;
        self.motion.thread.reset();
    }

    /// Esc in the list of models goes back to the thread, not out of AI. Says whether it did.
    pub(super) fn escape_ai(&mut self) -> bool {
        if self.menu.is_some() || !self.ai_scope() || !crate::ai::picking() || !self.read_query().is_empty() {
            return false;
        }
        crate::ai::leave_models();
        // A list still on its way has been called off, and nothing more is heard of it.
        self.ai.listing = None;
        if self.status.as_deref() == Some(super::ext::GETTING_MODELS) {
            self.status = None;
        }
        if self.ext_waiting.as_ref().is_some_and(|(ext, _)| ext == BuiltinExt::Ai.id()) {
            self.ext_waiting = None;
        }
        self.unpark_ai();
        self.refresh_results();
        self.redraw();
        true
    }

    /// The list of models came, or couldn't, while a menu covers AI: the rows behind the menu
    /// are made again, and without the list the parked question goes back behind it too. Says
    /// whether a menu was over AI.
    pub(super) fn relist_ai_behind(&mut self, failed: bool) -> bool {
        let ai = BuiltinExt::Ai.id();
        let Some(mut query) = self.menu.as_ref().filter(|menu| matches!(&menu.behind.scope, Scope::Extension { ext, .. } if ext == ai)).map(|menu| menu.behind.query.clone()) else {
            return false;
        };
        if failed && let Some(parked) = self.ai.parked.take() {
            query = parked;
        }
        let rows = self.ai_rows(&query);
        if let Some(menu) = &mut self.menu {
            menu.behind.query = query;
            menu.behind.rows = rows;
        }
        self.ai.thread = crate::ai::thread();
        self.redraw();
        true
    }

    pub(super) fn unpark_ai(&mut self) {
        if let Some(text) = self.ai.parked.take() {
            self.set_query_text(&text);
        }
    }

    /// Does one of the thread's actions, by its id. Says whether it was done here: getting the
    /// list of models goes online, so that one is left to be asked for.
    pub(super) fn run_ai_action(&mut self, action: &str) -> bool {
        if self.previewing {
            return false;
        }
        let query = self.open_extension_list().map(|(_, _, query)| query).unwrap_or_default();
        self.leave_menu();
        let send = self.send;
        let poke = move || send.post(WM_ORBIT_AI, 0, 0);
        let done = match action {
            "ask" | "ask-new" => crate::ai::ask(&query, action == "ask-new", poke).map(|()| self.asked_ai()),
            "again" => crate::ai::ask_again(poke).map(|()| self.asked_ai()),
            "stop" => {
                crate::ai::stop();
                Ok(())
            }
            "new" => {
                crate::ai::new_chat();
                self.ai.scroll = None;
                Ok(())
            }
            "forget" => {
                crate::ai::forget();
                Ok(())
            }
            "ollama" => crate::ai::use_ollama().map(|said| self.report(&said)),
            "models" => {
                // The box is for finding a model by name now. What was in it comes back after.
                // Kept even when it's empty, so that a name typed for a list that never comes
                // isn't left in the box as a question.
                if !query.is_empty() {
                    self.set_query_text("");
                }
                self.ai.parked = Some(query);
                return false;
            }
            other => match other.strip_prefix("model:") {
                Some(model) => crate::ai::use_model(model).map(|()| {
                    self.set_query_text("");
                    self.unpark_ai();
                }),
                None => return false,
            },
        };
        if let Err(why) = done {
            self.report(&why);
        }
        self.refresh_results();
        self.redraw();
        true
    }

    /// A question has just joined the thread: the box is empty for the next one, and the view
    /// goes to the question, at once.
    fn asked_ai(&mut self) {
        self.set_query_text("");
        self.ai.scroll = None;
        self.keyed = true;
        self.status = None;
    }

    /// Moves the thread by `by` pixels, down for more.
    fn scroll_ai(&mut self, by: i32) {
        let Drawn { at, most, .. } = self.ai.drawn;
        let from = self.ai.scroll.unwrap_or(at);
        self.ai.scroll = Some((from + by).clamp(0, most));
        self.redraw();
    }

    /// The arrows and Page Up and Down move through the thread, and Tab in an empty box goes back
    /// to the home search, the way it came.
    pub(super) fn on_ai_key(&mut self, vk: u16, ctrl: bool) -> Option<bool> {
        if ctrl {
            return None;
        }
        if !self.ai_thread_showing() {
            // The rows that set AI up, and the list of models: Tab leaves those the way it leaves
            // the thread, a step back each time.
            if vk == VK_TAB.0 && self.menu.is_none() && self.ai_scope() && unsafe { GetKeyState(0x10) } >= 0 && self.read_query().is_empty() {
                if !super::KEY_HELD.load(std::sync::atomic::Ordering::Relaxed) && !self.escape_ai() {
                    self.go_back_or_hide();
                }
                return Some(true);
            }
            return None;
        }
        let line = ui::scale(56, self.dpi);
        let page = (self.ai.drawn.page - line).max(line);
        match vk {
            v if v == VK_UP.0 => self.scroll_ai(-line),
            v if v == VK_DOWN.0 => self.scroll_ai(line),
            v if v == VK_PRIOR.0 => self.scroll_ai(-page),
            v if v == VK_NEXT.0 => self.scroll_ai(page),
            // Held down, Tab is one Tab: it doesn't go back and then straight in again.
            v if v == VK_TAB.0 && unsafe { GetKeyState(0x10) } >= 0 && self.read_query().is_empty() => {
                if !super::KEY_HELD.load(std::sync::atomic::Ordering::Relaxed) {
                    self.go_back_or_hide();
                }
            }
            _ => return None,
        }
        Some(true)
    }

    /// The wheel over the thread scrolls it. Says whether it did.
    pub(super) fn on_ai_wheel(&mut self, delta: i32) -> bool {
        if !self.ai_thread_showing() {
            return false;
        }
        // A notch is 120 and moves a few lines. A touchpad sends less at a time, and it adds up.
        let turned = self.ai.wheel_rest - delta * ui::scale(72, self.dpi);
        let by = turned / 120;
        self.ai.wheel_rest = turned - by * 120;
        if by != 0 {
            self.keyed = false;
            self.scroll_ai(by);
        }
        true
    }
}
