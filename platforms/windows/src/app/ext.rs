//! File search with Everything, and the commands and lists extensions add to the launcher.
//!
//! Files are searched on the files thread (`files.rs`), which answers with `WM_ORBIT_FILES`. An
//! extension's program runs on threads of its own (`extensions.rs`), and what it says comes back as
//! `WM_ORBIT_EXTENSION`. Only the answer to the newest question is shown; anything older is dropped.

use super::*;
use crate::everything::{self, FileHit, Problem};
use crate::extensions::{Event, EventKind, Installed};
use crate::files::{self, FileAnswer, FileReq, Files, Place};
use orbit_core::builtin_ext::{self, BuiltinExt};
use orbit_core::extension::{ActionKind, Item, ItemAction, Message, Mode, Request};
use orbit_core::settings::FileSort;

/// Left out of file results under the launcher's other results, and of the recent files: places
/// full of files nobody opens by hand. The file search itself searches everywhere.
const QUIET_PLACES: &str = r" !\appdata\ !\node_modules\ !\.git\ !c:\windows\ !\$recycle.bin\ !c:\programdata\ !\.cache\ !\temp\ !\.vs\";
/// How many files show under the launcher's other results.
const ROOT_FILES: u32 = 5;
/// The most the file search lists. Everything finds more, but nobody scrolls that far.
const LIST_FILES: u32 = 80;
/// Typing fewer characters than this finds too many files to be useful under other results.
pub(super) const ROOT_MIN_CHARS: usize = 3;
/// How often to look again while Everything is starting or still reading the drives.
const RETRY_MS: u32 = 1000;

/// What a keyword typed in the launcher opens.
pub(super) enum Jump {
    Files,
    Command { ext: String, command: String },
}

impl App {
    fn files(&mut self) -> &Files {
        let send = self.send;
        self.files.get_or_insert_with(|| Files::start(send, WM_ORBIT_FILES))
    }

    // --- Files ----------------------------------------------------------------------------

    /// Asks Everything for files matching the query, for the file search or under other results.
    pub(super) fn search_files(&mut self, place: Place, query: &str) {
        let everything = &self.settings.extensions.everything;
        if !everything.enabled {
            return;
        }
        let q = query.trim();
        let (text, max, sort) = match place {
            Place::Root => (format!("{q}{QUIET_PLACES}"), ROOT_FILES, everything.sort),
            // Nothing typed lists what changed last, which is usually what's wanted next.
            Place::List if q.is_empty() => (format!("file:{QUIET_PLACES}"), LIST_FILES, FileSort::Recent),
            Place::List => (q.to_string(), LIST_FILES, everything.sort),
        };
        self.file_seq += 1;
        let seq = self.file_seq;
        self.file_latest[place as usize] = seq;
        if place == Place::List {
            self.view.waiting = true;
        }
        self.files().search(seq, place, text, max, sort);
    }

    pub(super) fn on_files(&mut self, answer: FileAnswer) {
        match answer {
            FileAnswer::Icon { hash, size, pixels } => {
                let has_pixels = pixels.is_some();
                self.icons.insert(hash, size, pixels);
                if has_pixels && self.visible {
                    self.redraw();
                }
            }
            FileAnswer::Results { seq, place, result, .. } => {
                if seq != self.file_latest[place as usize] {
                    return;
                }
                match place {
                    // A problem is the file search's to explain. Under other results, files just don't show.
                    Place::Root => self.merge_root_files(result.unwrap_or_default()),
                    Place::List => self.show_file_list(result),
                }
            }
        }
    }

    fn file_row(&mut self, hit: &FileHit) -> Row {
        let path = hit.full_path();
        let hash = files::icon_hash(&path, false);
        self.remember_icon_path(hash, &path, false);
        let symbol = if hit.is_folder { GLYPH_FOLDER } else { GLYPH_FILE };
        let title = if hit.folder.is_empty() { format!("{} drive", hit.name) } else { hit.name.clone() };
        Row {
            title,
            subtitle: files::shown_folder(&hit.folder),
            kind: "File",
            icon: RowIcon::File(hash, symbol),
            accent: false,
            primary: Some(Op::OpenFile(path.clone())),
            keys: None,
            accessory: Some(files::kind_of(hit)),
            group: crate::rows::GROUP_USE,
            source: RowSource::File { path, is_folder: hit.is_folder },
        }
    }

    /// Where an icon that isn't loaded yet is to be read from, when its row comes into view.
    fn remember_icon_path(&mut self, hash: u64, path: &str, picture: bool) {
        // Thousands of files a session would add up. Rows still showing put theirs back.
        if self.icon_paths.len() > 4000 {
            self.icon_paths.clear();
        }
        self.icon_paths.entry(hash).or_insert_with(|| (path.to_string(), picture));
    }

    /// Asks for a file's icon, or an extension's picture, if the row showing it has one.
    pub(super) fn request_file_icon(&mut self, hash: u64, size: usize) {
        let Some((path, picture)) = self.icon_paths.get(&hash).cloned() else { return };
        if self.icons.touch(hash, size) {
            self.files().send(FileReq::Icon { hash, path, size, picture });
        }
    }

    /// Where the files under the launcher's other results start: their title, or the end.
    pub(super) fn root_files_start(&self) -> usize {
        let rows = &self.view.rows;
        match rows.iter().position(|row| matches!(row.source, RowSource::File { .. })) {
            Some(at) if at > 0 && rows[at - 1].is_header() => at - 1,
            Some(at) => at,
            None => rows.len(),
        }
    }

    /// Files go last, under a title of their own, so nothing above them moves when they arrive.
    fn merge_root_files(&mut self, hits: Vec<FileHit>) {
        if self.view.scope != Scope::Root || self.menu.is_some() {
            return;
        }
        let start = self.root_files_start();
        self.view.rows.truncate(start);
        if !hits.is_empty() {
            self.view.rows.push(Row::header("Files"));
            for hit in &hits {
                let row = self.file_row(hit);
                self.view.rows.push(row);
            }
        }
        self.view.select(self.view.selected);
        self.after_selection_change();
        self.redraw();
    }

    fn show_file_list(&mut self, result: Result<Vec<FileHit>, Problem>) {
        if self.view.scope != Scope::Files {
            return;
        }
        self.view.waiting = false;
        self.view.rows.clear();
        match result {
            Ok(hits) => {
                if self.read_query().trim().is_empty() && !hits.is_empty() {
                    self.view.rows.push(Row::header("Recently changed"));
                }
                for hit in &hits {
                    let row = self.file_row(hit);
                    self.view.rows.push(row);
                }
            }
            Err(problem) => {
                if matches!(problem, Problem::Loading) || self.everything_starting.is_some_and(|at| at.elapsed().as_secs() < 15) {
                    unsafe {
                        let _ = SetTimer(Some(self.main), TIMER_FILES_RETRY, RETRY_MS, None);
                    }
                }
                self.view.rows = self.everything_problem_rows(&problem);
            }
        }
        self.view.select(self.view.selected);
        self.after_selection_change();
        self.redraw();
    }

    /// What the file search shows when Everything can't answer, with what can be done about it.
    fn everything_problem_rows(&self, problem: &Problem) -> Vec<Row> {
        let mut rows = Vec::new();
        match problem {
            Problem::NotInstalled if self.everything_installing => {
                rows.push(Row::info("Installing Everything\u{2026}", "Windows asks for permission once. This takes a minute.", GLYPH_FILE));
            }
            Problem::NotInstalled => {
                rows.push(Row::op("Install Everything", problem.detail(), GLYPH_ADD, Op::EverythingInstall));
                rows.push(Row::op("Visit voidtools.com", "Everything's own website", GLYPH_WEB, Op::OpenUrl(everything::WEBSITE.into())));
            }
            Problem::NotRunning if self.everything_starting.is_some() => {
                rows.push(Row::info("Starting Everything\u{2026}", "", GLYPH_FILE));
            }
            Problem::NotRunning => rows.push(Row::op("Start Everything", problem.detail(), GLYPH_PLAY, Op::EverythingStart)),
            Problem::Loading => rows.push(Row::info(problem.title(), problem.detail(), GLYPH_FILE)),
            Problem::NoAnswer => rows.push(Row::op("Try again", format!("{}. {}", problem.title(), problem.detail()), GLYPH_REFRESH, Op::EverythingRetry)),
        }
        rows.push(Row::op("File search settings", "Turn it off, change its keyword, or which files come first", GLYPH_SETTINGS, Op::OpenExtensionsSettings));
        rows
    }

    pub(super) fn on_everything_installed(&mut self, result: Result<(), String>) {
        self.everything_installing = false;
        crate::settings_win::everything_changed();
        crate::setup::everything_changed();
        match result {
            Ok(()) => {
                self.everything_starting = Some(Instant::now());
                self.notify("Everything is installed", "Orbit can search your files now. Type f and a space in the launcher.");
            }
            Err(why) => self.report(&why),
        }
        if self.visible && self.view.scope == Scope::Files {
            self.refresh_results();
        }
    }

    pub(super) fn on_files_retry(&mut self) {
        if self.visible && self.view.scope == Scope::Files && self.menu.is_none() {
            self.refresh_results();
        }
    }

    // --- Running what a row offers --------------------------------------------------------

    /// The file and extension rows' actions.
    pub(super) fn execute_ext(&mut self, op: Op) {
        match op {
            Op::OpenFile(path) => {
                self.hide(false);
                launch::spawn(LaunchRequest::open(&path), self.send, WM_ORBIT_LAUNCH_FAILED);
                // Everything counts what's opened, for "most opened first".
                if let Some(files) = &self.files {
                    files.send(FileReq::Opened(path));
                }
            }
            Op::RevealFile(path) => {
                self.hide(false);
                reveal(&path, self.send);
            }
            Op::CopyPath(path) => {
                self.hide(true);
                if !clipboard::write_text(&path) {
                    self.report("Couldn't reach the clipboard");
                }
            }
            Op::CopyFile(path) => {
                self.hide(true);
                if !clipboard::write_files(&[path.as_str()]) {
                    self.report("Couldn't reach the clipboard");
                }
            }
            Op::OpenFileWith(path) => {
                self.hide(false);
                let request = LaunchRequest { file: "rundll32.exe".into(), parameters: format!("shell32.dll,OpenAs_RunDLL {path}"), working_dir: String::new(), run_as_admin: false };
                launch::spawn(request, self.send, WM_ORBIT_LAUNCH_FAILED);
            }
            Op::FileAsAdmin(path) => {
                self.hide(false);
                launch::spawn(LaunchRequest { run_as_admin: true, ..LaunchRequest::open(&path) }, self.send, WM_ORBIT_LAUNCH_FAILED);
            }
            Op::TerminalHere(path) => {
                self.hide(false);
                // A quoted path can't end in a backslash, or it escapes the quote: "C:\" becomes "C:\.".
                let folder = if path.ends_with('\\') { format!("{path}.") } else { path };
                let request = LaunchRequest { file: "wt.exe".into(), parameters: format!("-d \"{folder}\""), working_dir: String::new(), run_as_admin: false };
                launch::spawn(request, self.send, WM_ORBIT_LAUNCH_FAILED);
            }
            Op::EverythingInstall => {
                if self.everything_installing {
                    return;
                }
                self.everything_installing = true;
                let main = self.send;
                let _ = std::thread::Builder::new().name("orbit-everything-install".into()).spawn(move || {
                    let result = everything::install();
                    main.post(WM_ORBIT_EVERYTHING_INSTALLED, util::box_for_post(result), 0);
                });
                self.refresh_results();
            }
            Op::EverythingStart => {
                if everything::start() {
                    self.everything_starting = Some(Instant::now());
                    self.refresh_results();
                    unsafe {
                        let _ = SetTimer(Some(self.main), TIMER_FILES_RETRY, RETRY_MS, None);
                    }
                } else {
                    self.report("Couldn't start Everything. Start it from the Start menu.");
                }
            }
            Op::EverythingRetry => self.refresh_results(),
            Op::ExtAction { ext, command, item, action } => self.run_extension_action(ext, command, item, action),
            Op::OpenFilterMenu => self.open_filter_menu(),
            Op::ExtFilter(id) => self.choose_filter(id),
            Op::OpenExtensionsSettings => {
                self.hide(false);
                crate::settings_win::open_on_extensions(self.editor_context(), self.settings.clone(), self.dir.clone(), &self.catalog.apps);
                self.tell_settings(None);
            }
            _ => {}
        }
    }

    // --- Keywords -------------------------------------------------------------------------

    /// A keyword and a space at the start of the launcher's search, such as "ghi bug", opens what
    /// it belongs to. A quicklink with the same alias wins, as it was there first.
    pub(super) fn keyword_jump(&self, query: &str) -> Option<(Jump, String)> {
        let (word, rest) = query.split_once(' ')?;
        if word.is_empty() || self.settings.links.iter().any(|link| link.alias.eq_ignore_ascii_case(word)) {
            return None;
        }
        let everything = &self.settings.extensions.everything;
        if everything.enabled && !everything.alias.is_empty() && everything.alias.eq_ignore_ascii_case(word) {
            return Some((Jump::Files, rest.to_string()));
        }
        let matches = |keyword: &str| !keyword.is_empty() && keyword.eq_ignore_ascii_case(word);
        for ext in BuiltinExt::ALL.into_iter().filter(|ext| ext.is_provider() && ext.is_on(&self.settings)) {
            for command in ext.list_commands() {
                if matches(builtin_ext::command_keyword(&self.settings, ext.id(), command.id, command.keyword)) {
                    return Some((Jump::Command { ext: ext.id().to_string(), command: command.id.to_string() }, rest.to_string()));
                }
            }
        }
        for installed in &self.extensions {
            if !self.is_enabled(installed.id()) {
                continue;
            }
            for spec in &installed.manifest.commands {
                if spec.mode == Mode::List && matches(builtin_ext::command_keyword(&self.settings, installed.id(), &spec.id, &spec.keyword)) {
                    return Some((Jump::Command { ext: installed.id().to_string(), command: spec.id.clone() }, rest.to_string()));
                }
            }
        }
        None
    }

    /// Opens what a keyword belongs to, with what was typed after it. Going back returns to an
    /// empty search, not to the keyword, which would only open it again.
    pub(super) fn jump(&mut self, to: Jump, rest: String) {
        let scope = match to {
            Jump::Files => Scope::Files,
            Jump::Command { ext, command } => match self.extension_scope(&ext, &command) {
                Some(scope) => scope,
                None => return,
            },
        };
        self.push_view();
        if let Some(saved) = self.view.stack.last_mut() {
            saved.query.clear();
            saved.selected = 0;
        }
        self.status = None;
        self.set_query_text(&rest);
        self.set_scope(scope, true);
    }

    // --- Extensions -----------------------------------------------------------------------

    /// Whether an item answers to a keyword and a space, rather than an alias: Everything, once
    /// it has one, and every command that opens a list.
    pub(super) fn opens_with_keyword(&self, key: &str) -> bool {
        key == crate::settings_win::FILES_KEY
            || self.catalog.extension_commands.iter().any(|command| command.keyword.is_some() && crate::catalog::extension_key(&command.ext, &command.command) == key)
    }

    /// Finds the extensions in the extensions folder again, and gives the catalog their commands.
    pub fn discover_extensions(&mut self) {
        let (found, broken) = crate::extensions::discover(&self.dir);
        // A program from a folder that's gone or changed stops. It starts again when next used.
        for old in &self.extensions {
            if !found.contains(old) {
                self.runners.stop(old.id());
            }
        }
        let mut commands = Vec::new();
        for installed in &found {
            let icon = installed.icon_path().map(|path| path.to_string_lossy().into_owned());
            if let Some(path) = &icon {
                let hash = files::icon_hash(path, true);
                self.remember_icon_path(hash, path, true);
            }
            for spec in &installed.manifest.commands {
                commands.push(crate::catalog::ExtCommand {
                    ext: installed.id().to_string(),
                    command: spec.id.clone(),
                    title: spec.title.clone(),
                    subtitle: if spec.subtitle.is_empty() { installed.manifest.name.clone() } else { spec.subtitle.clone() },
                    keywords: format!("{} {}", spec.keywords, installed.manifest.name),
                    icon: icon.clone(),
                    keyword: (spec.mode == Mode::List).then(|| spec.keyword.clone()),
                });
            }
        }
        // The lists that come with Orbit. The catalog leaves out those turned off.
        for ext in BuiltinExt::ALL.into_iter().filter(|ext| ext.is_provider()) {
            for command in ext.list_commands() {
                commands.push(crate::catalog::ExtCommand {
                    ext: ext.id().to_string(),
                    command: command.id.to_string(),
                    title: command.title.to_string(),
                    subtitle: command.subtitle.to_string(),
                    keywords: format!("{} {}", command.keywords, ext.name()),
                    keyword: Some(command.keyword.to_string()),
                    icon: None,
                });
            }
        }
        self.extensions = found;
        self.broken_extensions = broken;
        self.catalog.extension_commands = commands;
        self.catalog.rebuild(&self.settings);
    }

    /// Stops the programs of extensions that were turned off.
    pub(super) fn stop_disabled_extensions(&mut self) {
        let off: Vec<String> = self.extensions.iter().map(|e| e.id().to_string()).filter(|id| !self.settings.extensions.enabled.contains(id)).collect();
        for id in off {
            self.runners.stop(&id);
        }
        // What GitHub or AI Usage said goes with them.
        if BuiltinExt::ALL.into_iter().any(|ext| ext.is_provider() && !ext.is_on(&self.settings)) {
            self.providers.forget();
        }
    }

    /// An extension command's row icon: the symbol of one that comes with Orbit, or a folder
    /// extension's picture, or the extensions symbol.
    pub(super) fn extension_icon(&self, ext: &str, icon: Option<&str>) -> RowIcon {
        if let Some(builtin) = BuiltinExt::from_id(ext) {
            return RowIcon::Glyph(crate::rows::extension_glyph(builtin));
        }
        match icon {
            Some(path) => RowIcon::File(files::icon_hash(path, true), GLYPH_EXTENSION),
            None => RowIcon::Glyph(GLYPH_EXTENSION),
        }
    }

    fn installed(&self, ext: &str) -> Option<Installed> {
        self.extensions.iter().find(|installed| installed.id() == ext).cloned()
    }

    fn is_enabled(&self, ext: &str) -> bool {
        builtin_ext::extension_on(&self.settings, ext)
    }

    /// The display name of an extension, built in or from a folder.
    fn extension_name(&self, ext: &str) -> String {
        match BuiltinExt::from_id(ext) {
            Some(builtin) => builtin.name().to_string(),
            None => self.installed(ext).map_or_else(|| ext.to_string(), |installed| installed.manifest.name),
        }
    }

    /// The list scope for a command, or `None` after saying why it can't open.
    fn extension_scope(&mut self, ext: &str, command: &str) -> Option<Scope> {
        if let Some(builtin) = BuiltinExt::from_id(ext) {
            if !builtin.is_on(&self.settings) {
                self.report(&format!("{} is turned off. Turn it on in Settings, under Extensions.", builtin.name()));
                return None;
            }
            let Some(spec) = builtin.list_command(command) else {
                self.report(&format!("{} has no such command.", builtin.name()));
                return None;
            };
            if builtin == BuiltinExt::Ai {
                self.enter_ai();
            }
            return Some(Scope::Extension { ext: ext.to_string(), command: command.to_string(), title: spec.title.to_string(), placeholder: spec.placeholder.to_string() });
        }
        let Some(installed) = self.installed(ext) else {
            self.report("That extension isn't installed any more.");
            return None;
        };
        if !self.is_enabled(ext) {
            self.report(&format!("{} is turned off. Turn it on in Settings, under Extensions.", installed.manifest.name));
            return None;
        }
        let Some(spec) = installed.manifest.command(command) else {
            self.report(&format!("{} no longer has that command.", installed.manifest.name));
            return None;
        };
        Some(Scope::Extension { ext: ext.to_string(), command: command.to_string(), title: spec.title.clone(), placeholder: spec.placeholder.clone() })
    }

    /// Runs a command: opens its list, or runs it once.
    pub(super) fn open_extension_command(&mut self, ext: &str, command: &str) {
        if let Some(builtin) = BuiltinExt::from_id(ext) {
            if !builtin.is_on(&self.settings) {
                self.report(&format!("{} is turned off. Turn it on in Settings, under Extensions.", builtin.name()));
                return;
            }
            if let Some(tool) = crate::integrations::Tool::of_extension(builtin) {
                self.execute(Op::OpenVault(tool));
            } else if builtin.list_command(command).is_some() || builtin.builtins().is_empty() {
                // A list comes first: Spotlight has lists and commands of Orbit's own.
                if let Some(scope) = self.extension_scope(ext, command) {
                    self.enter_scope(scope, qpc());
                }
            } else if let Some(list) = builtin.list_commands().first() {
                // A list it once had, kept as someone's alias or hotkey: its search is what's
                // left of it. Running one of its commands in its place would do something that
                // was never asked for, such as pausing the music.
                if let Some(scope) = self.extension_scope(ext, list.id) {
                    self.enter_scope(scope, qpc());
                }
            } else if let Some(&first) = builtin.builtins().first() {
                self.run_builtin(first);
            }
            return;
        }
        let Some(installed) = self.installed(ext) else {
            self.report("That extension isn't installed any more.");
            return;
        };
        let Some(spec) = installed.manifest.command(command).cloned() else {
            self.report(&format!("{} no longer has that command.", installed.manifest.name));
            return;
        };
        if spec.mode == Mode::List {
            if let Some(scope) = self.extension_scope(ext, command) {
                self.enter_scope(scope, qpc());
            }
            return;
        }
        if !self.is_enabled(ext) {
            self.report(&format!("{} is turned off. Turn it on in Settings, under Extensions.", installed.manifest.name));
            return;
        }
        self.ext_requests += 1;
        let id = self.ext_requests;
        match self.runners.send(&installed, &Request::Run { id, command: command.to_string() }, self.send, WM_ORBIT_EXTENSION) {
            Ok(_) => {
                self.ext_waiting = Some((ext.to_string(), id));
                if self.visible {
                    self.status = Some(format!("{}\u{2026}", spec.title));
                    self.redraw();
                }
            }
            Err(why) => self.report(&format!("{} couldn't start. {why}", installed.manifest.name)),
        }
        self.arm_extension_idle();
    }

    /// The filter chosen for a list, or empty for everything.
    fn chosen_filter(&self, ext: &str, command: &str) -> String {
        self.ext_filter.get(&format!("{ext}/{command}")).cloned().unwrap_or_default()
    }

    /// Asks the extension whose list is open for what matches the query, under the filter chosen.
    pub(super) fn search_extension(&mut self, ext: &str, command: &str, query: &str) {
        let filter = self.chosen_filter(ext, command);
        if let Some(builtin) = BuiltinExt::from_id(ext).filter(|builtin| builtin.is_provider()) {
            if !builtin.is_on(&self.settings) {
                self.view.rows = vec![Row::info(format!("{} is turned off", builtin.name()), "Turn it on in Settings, under Extensions", GLYPH_WARNING)];
                return;
            }
            // AI answers here and now: its thread, or its rows, never wait on anything.
            if builtin == BuiltinExt::Ai {
                self.show_ai(query);
                return;
            }
            self.ext_requests += 1;
            let id = self.ext_requests;
            self.ext_waiting = Some((ext.to_string(), id));
            if self.previewing {
                let said = crate::providers::preview(builtin, command, id, query, &filter, &self.dir);
                self.on_extension(Event { ext: ext.to_string(), run: 0, kind: EventKind::Said(said) });
                return;
            }
            self.providers.search(builtin, command, id, query, &filter, false, self.send, WM_ORBIT_EXTENSION);
            if self.view.rows.is_empty() {
                self.view.rows.push(Row::info("Loading\u{2026}", "", crate::rows::extension_glyph(builtin)));
            }
            return;
        }
        let Some(installed) = self.installed(ext).filter(|_| self.is_enabled(ext)) else {
            self.view.rows = vec![Row::info("This extension isn't available", "It was removed or turned off in Settings", GLYPH_WARNING)];
            return;
        };
        self.ext_requests += 1;
        let id = self.ext_requests;
        let request = Request::Search { id, command: command.to_string(), query: query.to_string(), filter };
        match self.runners.send(&installed, &request, self.send, WM_ORBIT_EXTENSION) {
            Ok(_) => {
                self.ext_waiting = Some((ext.to_string(), id));
                if self.view.rows.is_empty() {
                    self.view.rows.push(Row::info("Loading\u{2026}", "", GLYPH_EXTENSION));
                }
            }
            Err(why) => self.view.rows = vec![Row::info(format!("{} couldn't start", installed.manifest.name), why, GLYPH_WARNING)],
        }
        self.arm_extension_idle();
    }

    /// A row for an item in a list. `installed` is the folder extension it came from, or `None` for
    /// one that comes with Orbit.
    fn extension_row(&mut self, ext: &str, installed: Option<&Installed>, command: &str, item: Item) -> Row {
        let picture = installed.zip(item.icon.as_deref()).and_then(|(installed, icon)| installed.item_icon(icon));
        let icon = match picture {
            Some((path, picture)) => {
                let hash = files::icon_hash(&path, picture);
                self.remember_icon_path(hash, &path, picture);
                RowIcon::File(hash, GLYPH_EXTENSION)
            }
            None => self.extension_icon(ext, installed.and_then(|installed| installed.icon_path()).map(|path| path.to_string_lossy().into_owned()).as_deref()),
        };
        // A symbol can take the item's colour, as a pull request's does its state's.
        let icon = match (icon, item.tint) {
            (RowIcon::Glyph(glyph), Some(tone)) => RowIcon::Tinted(glyph, tone),
            (icon, _) => icon,
        };
        let ext = ext.to_string();
        let primary = item.actions.first().map(|action| Op::ExtAction { ext: ext.clone(), command: command.to_string(), item: item.id.clone(), action: action.clone() });
        Row {
            title: item.title,
            subtitle: item.subtitle,
            kind: "",
            icon,
            accent: false,
            primary,
            keys: None,
            accessory: (!item.accessory.is_empty()).then_some(item.accessory),
            group: crate::rows::GROUP_USE,
            source: RowSource::Extension { ext, command: command.to_string(), item: item.id, actions: item.actions, meters: item.meters, tags: item.tags, number: item.number, detail: item.detail },
        }
    }

    /// An answer's items as rows, under a heading wherever their section changes.
    pub(super) fn extension_rows(&mut self, ext: &str, installed: Option<&Installed>, command: &str, items: Vec<Item>) -> Vec<Row> {
        let sectioned = items.iter().any(|item| !item.section.is_empty());
        let mut rows = Vec::with_capacity(items.len() + 2);
        let mut section: Option<String> = None;
        for item in items {
            if sectioned && section.as_deref() != Some(item.section.as_str()) {
                if !item.section.is_empty() {
                    rows.push(Row::header(item.section.clone()));
                }
                section = Some(item.section.clone());
            }
            rows.push(self.extension_row(ext, installed, command, item));
        }
        rows
    }

    /// The filter drop-down's choices for the list showing, the one chosen ticked.
    pub(super) fn open_filter_menu(&mut self) {
        if self.emoji_list_showing() {
            self.open_emoji_filter_menu();
            return;
        }
        let Some((ext, command, _)) = self.open_extension_list() else { return };
        if self.ext_filters.len() < 2 {
            return;
        }
        let chosen = self.shown_filter(&ext, &command);
        let rows: Vec<Row> = self
            .ext_filters
            .iter()
            .map(|option| {
                let mine = option.id == chosen;
                let mut row = Row::op(option.title.clone(), option.subtitle.clone(), if mine { GLYPH_CHECK } else { ' ' }, Op::ExtFilter(option.id.clone()));
                row.accent = mine;
                row
            })
            .collect();
        let at = rows.iter().position(|row| row.accent).unwrap_or(0);
        self.leave_menu();
        self.open_menu(MenuSide::Drop, ui::FILTER_MENU_TITLE.to_string(), rows);
        self.view.select(at);
        self.after_selection_change();
        self.redraw();
    }

    /// Opens the filter drop-down's menu, or closes it if it's open.
    pub(super) fn toggle_filter_menu(&mut self) {
        if self.filter_menu_open() {
            self.close_menu();
        } else {
            self.open_filter_menu();
        }
    }

    /// The filter in force on a list, as its drop-down shows it: the one chosen if it's still on
    /// offer, or the first, which is everything.
    pub(super) fn shown_filter(&self, ext: &str, command: &str) -> String {
        let chosen = self.chosen_filter(ext, command);
        if self.ext_filters.iter().any(|option| option.id == chosen) { chosen } else { self.ext_filters.first().map(|option| option.id.clone()).unwrap_or_default() }
    }

    /// What the filter drop-down says: the title of the filter in force, and whether it narrows the
    /// list, which is any but the first.
    pub fn filter_label(&self) -> Option<(String, bool)> {
        if self.emoji_list_showing() {
            return Some((emoji_filter_title(self.emoji_filter), self.emoji_filter != EmojiFilter::All));
        }
        let Scope::Extension { ext, command, .. } = self.menu.as_ref().map_or(&self.view.scope, |menu| &menu.behind.scope) else { return None };
        if self.ext_filters.len() < 2 {
            return None;
        }
        let shown = self.shown_filter(ext, command);
        let at = self.ext_filters.iter().position(|option| option.id == shown)?;
        Some((self.ext_filters[at].title.clone(), at > 0))
    }

    /// Whether the filter drop-down's menu is the one open.
    pub fn filter_menu_open(&self) -> bool {
        self.menu.is_some() && matches!(&self.view.scope, Scope::Actions { of } if of == ui::FILTER_MENU_TITLE)
    }

    /// Narrows the list showing to a filter, and asks for it again.
    fn choose_filter(&mut self, id: String) {
        let Some((ext, command, _)) = self.open_extension_list() else { return };
        self.leave_menu();
        let key = format!("{ext}/{command}");
        let first = self.ext_filters.first().map(|option| option.id.clone()).unwrap_or_default();
        if id == first {
            self.ext_filter.remove(&key);
        } else {
            self.ext_filter.insert(key, id);
        }
        self.view.reset_position();
        self.refresh_results();
        self.redraw();
    }

    /// The extension whose list is showing, behind a menu or not, and the text typed in it.
    pub(super) fn open_extension_list(&self) -> Option<(String, String, String)> {
        let (scope, query) = match &self.menu {
            Some(menu) => (&menu.behind.scope, menu.behind.query.clone()),
            None => (&self.view.scope, self.read_query()),
        };
        match scope {
            Scope::Extension { ext, command, .. } => Some((ext.clone(), command.clone(), query)),
            _ => None,
        }
    }

    pub(super) fn on_extension(&mut self, event: Event) {
        let builtin = BuiltinExt::from_id(&event.ext);
        // News from a program that has since been stopped, or started again, is old news. The
        // lists that come with Orbit have no program; only the newest question's answer counts.
        if builtin.is_none() && self.runners.current_run(&event.ext) != Some(event.run) {
            return;
        }
        let name = self.extension_name(&event.ext);
        let waited_on = |app: &App, id: u64| app.ext_waiting.as_ref().is_some_and(|(ext, waiting)| *ext == event.ext && *waiting == id);
        let showing = self.menu.is_none() && matches!(&self.view.scope, Scope::Extension { ext, .. } if *ext == event.ext);
        // AI's rows are made at once from its own chat. All it ever waits for is its list of
        // models, and when that has come, or couldn't, the rows are made again for what's typed
        // now: the name of a model typed while it was on its way narrows the list straight away.
        if builtin == Some(BuiltinExt::Ai) {
            if let EventKind::Said(said) = event.kind {
                // Only the list that's still wanted: one called off with Esc just as it arrived,
                // or an older one, changes nothing.
                let id = match &said {
                    Message::Items { id, .. } | Message::Done { id, .. } | Message::Error { id, .. } => *id,
                    Message::Notify { .. } => return,
                };
                if self.ai.listing != Some(id) {
                    return;
                }
                self.ai.listing = None;
                if waited_on(self, id) {
                    self.ext_waiting = None;
                }
                let failed = match said {
                    Message::Error { message, .. } => Some(message),
                    _ => None,
                };
                if showing {
                    if self.status.as_deref() == Some(GETTING_MODELS) {
                        self.status = None;
                    }
                    if let Some(message) = failed {
                        // Without the list the chat stays, with the question that was typed back
                        // in the box and why under it.
                        self.unpark_ai();
                        self.refresh_results();
                        self.report(&message);
                    } else {
                        self.refresh_results();
                        self.redraw();
                    }
                } else if self.relist_ai_behind(failed.is_some())
                    && let Some(message) = failed
                {
                    self.report(&message);
                }
            }
            return;
        }
        match event.kind {
            EventKind::Ended(why) => {
                self.runners.ended(&event.ext, event.run);
                let was_waiting = self.ext_waiting.as_ref().is_some_and(|(ext, _)| *ext == event.ext);
                self.ext_waiting = None;
                if showing {
                    self.view.rows = vec![Row::info(format!("{name} stopped"), why, GLYPH_WARNING)];
                    self.view.select(0);
                    self.redraw();
                } else if was_waiting {
                    let message = if why.is_empty() { format!("{name} stopped.") } else { format!("{name} stopped: {why}") };
                    self.report(&message);
                }
            }
            EventKind::Said(Message::Items { id, items, empty, filters }) => {
                if !waited_on(self, id) || !showing {
                    return;
                }
                self.ext_waiting = None;
                if builtin.is_some() {
                    // "Refreshing…" or "Marking as read…" is done.
                    self.status = None;
                }
                let installed = self.installed(&event.ext);
                if builtin.is_none() && installed.is_none() {
                    return;
                }
                let Scope::Extension { command, .. } = self.view.scope.clone() else { return };
                self.ext_filters = filters;
                let mut rows = self.extension_rows(&event.ext, installed.as_ref(), &command, items);
                if rows.is_empty() {
                    rows.push(Row::info(empty.unwrap_or_else(|| "Nothing found".into()), "", GLYPH_INFO));
                }
                self.view.rows = rows;
                self.view.select(self.view.selected);
                self.after_selection_change();
                self.redraw();
            }
            EventKind::Said(Message::Done { id, message, close }) => {
                let waited = waited_on(self, id);
                if waited {
                    self.ext_waiting = None;
                }
                // Only the view that asked is closed, and only its footer cleared: not a launcher
                // opened again since, and not one that has gone back or on to something else. An
                // answer that a newer request has overtaken leaves the footer to that one.
                let still_there = id > self.ext_before_view;
                if close && waited && still_there {
                    self.hide(true);
                }
                if let Some(message) = message {
                    self.report(&message);
                } else if self.visible && waited && still_there {
                    self.status = None;
                    self.redraw();
                }
            }
            EventKind::Said(Message::Error { id, message }) => {
                if !waited_on(self, id) {
                    return;
                }
                self.ext_waiting = None;
                if builtin.is_some() {
                    self.status = None;
                }
                if showing {
                    self.view.rows = vec![Row::info(message, name, GLYPH_WARNING)];
                    self.view.select(0);
                    self.redraw();
                } else {
                    self.report(&format!("{name}: {message}"));
                }
            }
            EventKind::Said(Message::Notify { message }) => self.report(&message),
        }
    }

    fn run_extension_action(&mut self, ext: String, command: String, item: String, action: ItemAction) {
        match action.kind {
            ActionKind::Open(target) => {
                self.hide(false);
                if orbit_core::extension::is_full_path(&target) {
                    launch::spawn(LaunchRequest::open(&target), self.send, WM_ORBIT_LAUNCH_FAILED);
                } else {
                    self.open_url(&target);
                }
            }
            ActionKind::Reveal(path) => {
                self.hide(false);
                reveal(&path, self.send);
            }
            ActionKind::Copy(text) => self.execute(Op::Copy(text)),
            ActionKind::Paste(text) => self.execute(Op::PasteText(text)),
            ActionKind::SetQuery(text) => self.execute(Op::SetQuery(text)),
            ActionKind::Callback(action_id) if ext == BuiltinExt::Ai.id() && action_id == "key" => {
                // The key is read here, on the launcher's own thread, which owns the clipboard,
                // and then cleared from it and from Orbit's clipboard history.
                self.leave_menu();
                let copied = crate::clipboard::take_text();
                if let Some(text) = copied.clone().filter(|text| !text.trim().is_empty()) {
                    self.worker.send(crate::worker::Req::ClipForgetText { text });
                }
                match crate::ai::take_key(copied) {
                    Ok(said) => {
                        self.report(&said);
                        self.refresh_results();
                    }
                    Err(why) => self.report(&why),
                }
            }
            // The thread's own actions are done at once. Only the list of models has to be fetched.
            ActionKind::Callback(action_id) if ext == BuiltinExt::Ai.id() && self.run_ai_action(&action_id) => {}
            // Enter held down on a song is one Play, not one for every repeat of the key.
            ActionKind::Callback(_) if ext == BuiltinExt::Spotlight.id() && super::KEY_HELD.load(std::sync::atomic::Ordering::Relaxed) => {}
            ActionKind::Callback(action_id) => {
                let query = self.open_extension_list().map(|(_, _, query)| query).unwrap_or_default();
                let filter = self.chosen_filter(&ext, &command);
                self.leave_menu();
                if let Some(builtin) = BuiltinExt::from_id(&ext).filter(|builtin| builtin.is_provider()) {
                    self.ext_requests += 1;
                    let id = self.ext_requests;
                    self.ext_waiting = Some((ext, id));
                    if builtin == BuiltinExt::Ai {
                        self.ai.listing = Some(id);
                    }
                    if self.previewing {
                        let said = crate::providers::preview(builtin, &command, id, &query, &filter, &self.dir);
                        self.on_extension(Event { ext: builtin.id().to_string(), run: 0, kind: EventKind::Said(said) });
                    } else {
                        self.providers.action(builtin, &command, &item, &action_id, id, &query, &filter, self.send, WM_ORBIT_EXTENSION);
                        self.status = Some(match action_id.as_str() {
                            "read" => "Marking as read\u{2026}".into(),
                            "models" => GETTING_MODELS.into(),
                            _ if builtin == BuiltinExt::Spotlight => "Telling Spotlight\u{2026}".into(),
                            _ => "Refreshing\u{2026}".into(),
                        });
                        if builtin == BuiltinExt::Ai {
                            // The list is on its way: the thread's row, and its Ask, make way.
                            let query = self.read_query();
                            self.show_ai(&query);
                        }
                    }
                    self.redraw();
                    return;
                }
                let Some(installed) = self.installed(&ext) else { return };
                self.ext_requests += 1;
                let id = self.ext_requests;
                let request = Request::Action { id, command, item, action: action_id, query, filter };
                match self.runners.send(&installed, &request, self.send, WM_ORBIT_EXTENSION) {
                    Ok(_) => self.ext_waiting = Some((ext, id)),
                    Err(why) => self.report(&format!("{} couldn't start. {why}", installed.manifest.name)),
                }
                self.redraw();
            }
        }
    }

    /// Programs left idle are stopped a while after the launcher was last used.
    pub(super) fn arm_extension_idle(&mut self) {
        if self.runners.any_running() {
            let after = crate::extensions::IDLE_STOP.as_millis() as u32 + 5_000;
            unsafe {
                let _ = SetTimer(Some(self.main), TIMER_EXT_IDLE, after, None);
            }
        }
    }

    pub(super) fn on_extension_idle(&mut self) {
        self.runners.stop_idle();
        self.arm_extension_idle();
    }
}

/// Shows a file or folder selected in File Explorer.
fn reveal(path: &str, send: SendHwnd) {
    let request = LaunchRequest { file: "explorer.exe".into(), parameters: format!("/select,\"{path}\""), working_dir: String::new(), run_as_admin: false };
    launch::spawn(request, send, WM_ORBIT_LAUNCH_FAILED);
}

/// What the launcher says while AI's list of models is fetched.
pub(super) const GETTING_MODELS: &str = "Getting models\u{2026}";

impl App {
    /// Settings added an extension, or wants one taken away. The folder is looked at again either
    /// way, and Settings is made again to show what's there now.
    pub(super) fn on_extensions_changed(&mut self, change: Option<crate::extensions::Change>) {
        let mut message = None;
        match change {
            Some(crate::extensions::Change::Remove(dir)) => {
                if let Some(installed) = self.extensions.iter().find(|installed| installed.dir == dir).cloned() {
                    // Its program may be running from that folder.
                    self.runners.stop(installed.id());
                    match crate::extensions::remove(&installed, &self.dir) {
                        Ok(()) => {
                            let id = installed.id().to_string();
                            self.settings.extensions.enabled.retain(|on| *on != id);
                            let prefix = format!("{id}/");
                            self.settings.extensions.keywords.retain(|key, _| !key.starts_with(&prefix));
                            self.save_settings();
                            message = Some(format!("Removed {}", installed.manifest.name));
                        }
                        Err(why) => message = Some(why),
                    }
                }
            }
            Some(crate::extensions::Change::Added(name)) => message = Some(format!("Added {name}. Turn it on to use it.")),
            None => {}
        }
        self.discover_extensions();
        self.reopen_settings();
        if let Some(message) = message {
            self.report(&message);
        }
        if self.visible {
            self.refresh_results();
        }
    }
}

/// What the Emoji & Symbols filter drop-down calls each choice.
fn emoji_filter_title(filter: EmojiFilter) -> String {
    match filter {
        EmojiFilter::All => "All".into(),
        EmojiFilter::Emoji => "All Emoji".into(),
        EmojiFilter::Symbols => "All Symbols".into(),
        EmojiFilter::Group(group) => orbit_core::emoji::groups().get(group as usize).copied().unwrap_or("All").into(),
    }
}

impl App {
    /// Whether the Emoji & Symbols list is showing, behind a menu or not.
    fn emoji_list_showing(&self) -> bool {
        matches!(self.menu.as_ref().map_or(&self.view.scope, |menu| &menu.behind.scope), Scope::Emoji)
    }

    /// The Emoji & Symbols filter drop-down: everything, all emoji, each emoji group, all
    /// symbols, then each symbol group, the one chosen ticked.
    fn open_emoji_filter_menu(&mut self) {
        let groups = orbit_core::emoji::groups();
        let first_symbol = orbit_core::emoji::first_symbol_group();
        let mut choices = vec![EmojiFilter::All, EmojiFilter::Emoji];
        choices.extend((0..first_symbol).map(|group| EmojiFilter::Group(group as u8)));
        choices.push(EmojiFilter::Symbols);
        choices.extend((first_symbol..groups.len()).map(|group| EmojiFilter::Group(group as u8)));
        let rows: Vec<Row> = choices
            .into_iter()
            .map(|choice| {
                let mine = choice == self.emoji_filter;
                let mut row = Row::op(emoji_filter_title(choice), "", if mine { GLYPH_CHECK } else { ' ' }, Op::EmojiFilter(choice));
                row.accent = mine;
                row
            })
            .collect();
        let at = rows.iter().position(|row| row.accent).unwrap_or(0);
        self.leave_menu();
        self.open_menu(MenuSide::Drop, ui::FILTER_MENU_TITLE.to_string(), rows);
        self.view.select(at);
        self.after_selection_change();
        self.redraw();
    }

    /// Narrows the Emoji & Symbols list to a filter.
    pub(super) fn choose_emoji_filter(&mut self, filter: EmojiFilter) {
        self.leave_menu();
        self.emoji_filter = filter;
        self.view.reset_position();
        self.refresh_results();
        self.redraw();
    }
}
