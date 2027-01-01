# Decisions

Why Orbit is built the way it is. Figures come from the Windows reference machine unless stated, and [PERFORMANCE_BUDGET.md](PERFORMANCE_BUDGET.md) has the method and full results.

## Native hosts over a shared Rust core

**Decision.** Search, settings, hotkey logic and storage are shared Rust crates. Windows is a pure-Rust Win32 and GDI host. macOS is an AppKit host in Swift that calls Rust through `orbit-ffi`, a C ABI.

**Why.** The brief rules out Electron, resident Chromium and Node. Using each platform's own window system also keeps the things users notice native: focus, text input, tabbing and screen readers.

**Cost.** Each UI is written twice. Features can land on one platform first, and some have: see [ROADMAP.md](ROADMAP.md).

## GDI drawing on Windows, not Direct2D or a UI toolkit

**Decision.** The launcher draws into a CPU backbuffer and copies it to the window.

**Why.** It adds no GPU process memory or heavy dependency, and it draws fast enough. Key to visible is p95 1.75 ms in the last full benchmark.

**Cost.** Rounded corners, icons and keycaps are drawn by our own helpers in `gfx.rs`.

## CPU-drawn surface on macOS

**Decision.** The macOS launcher draws with the CPU into an IOSurface.

**Why.** The first version's GPU-backed path showed up in memory use. This change is the "GPU memory fix" in the macOS results.

**Cost.** Resident size is still 118 MB after use, which is over the budget's figure, though most of it is shared system frameworks. Footprint, which excludes those, is about 30 MB.

## Real Win32 controls in Settings, painted in Orbit's colours

**Decision.** Settings and snippet windows use real `BUTTON`, `EDIT`, `LISTBOX` and `COMBOBOX` controls. Their faces are painted through `NM_CUSTOMDRAW`, owner draw, a subclass for the closed drop-down, and rounded fields the parent paints behind borderless edits.

**Why.** The first version looked like a classic light dialog, which the owner rightly flagged. Drawing custom controls from scratch would have lost tabbing, accessibility and text editing. Painting real ones keeps them.

**Cost.** Each control type needs its own painting path, and high-contrast colours go through the theme rather than the controls' defaults.

## Game detection needs a fullscreen window plus a game signal

**Decision.** HyperKey steps aside only when the window in front fills its monitor and either its program is recognised as a game (Windows' game list, a store library folder, an Unreal shipping name) or Windows reports exclusive Direct3D fullscreen.

**Why.** The first rule, any fullscreen window, broke Hyper+C for the owner in a non-game window that filled the monitor. No single signal is enough on its own: Windows' list on this machine includes `javaw.exe`, and borderless games don't report exclusive fullscreen. Hence fullscreen is required for every signal.

**Cost.** A borderless game outside known folders and missing from Windows' list isn't recognised. The exclusion list is the way out, and Settings says so. Reading loaded modules (DirectX, Vulkan) was rejected as heavier and more intrusive.

**Measured.** `SHQueryUserNotificationState`: p50 57 µs, p99 88 µs, max 300 µs over 2,000 calls via .NET P/Invoke. Called only when a window already fills the monitor, as the trigger goes down, so ordinary typing never pays for it.

## One key, one item

**Decision.** An item has at most one hotkey and a hotkey runs one item, across HyperKey mappings and direct shortcuts. Assigning replaces, and a key already in use asks first.

**Why.** With several possible hotkeys per item, the row badge and the Set, Change and Remove menu items would be ambiguous.

**Cost.** Setting a hotkey from the menu can't give one app two keys. The "Edit as text" view in Settings can still produce that, and the next assign from the menu replaces them.

## Press-again minimizes only apps

**Decision.** An app's hotkey minimizes it when it's already in front. Commands aren't toggled, and launcher views keep their existing close-on-second-press.

**Why.** It's what the owner asked for, and "minimize" has no meaning for a command. On by default, with a switch in General.

## Hook callback does no real work

**Decision.** The low-level keyboard hook runs on its own highest-priority thread, updates small in-memory state and posts messages. No database, no process start. The game list is read on a short-lived thread, never in the callback.

**Why.** Windows drops slow hooks, and a slow hook delays every key press on the machine. The brief requires it.

## SQLite for notes, snippets and clipboard

**Decision.** One SQLite database with FTS for search, used from a data thread. Windows trims the working set 15 s after hide.

**Why.** It's dependable and can be read with common tools, which suits the brief's data-portability goals. Notes search stayed at p95 22.8 ms over 10,000 notes after adding an index on `id DESC` for recent-note listing.

**Cost.** A 5 MB note leaves about 16.9 MB of private memory until restart.

## Orbit's highlight colour follows Windows

**Decision.** On Windows, the highlight colour comes from the system accent (`AccentPalette` in the registry), using the shade Windows uses for each theme: one step lighter on dark, one step darker on light. Text on it is black or white, whichever reads better. If the accent would be too faint against the background, it moves towards the text colour until it reaches 3:1 contrast. If it can't be read, Orbit uses Windows' default blue. The logo stays orange.

**Why.** A fixed orange made the app look unlike the rest of the desktop, and the owner disliked it. A pale accent is a real case: the first machine this ran on has a light grey accent, which is close to invisible on a light background without the contrast rule.

**Cost.** One registry read each time the theme is resolved, which only happens at start and when a system setting changes.

## App lists are a search box, not typed program names

**Decision.** The three lists of excluded apps in Settings are a search box over a list of apps, with Browse for anything not listed. A typed name that matches nothing can still be added as a program name. `settings.json` still stores program names such as `game.exe`, because that's what's compared with the app in front.

**Why.** Nobody should need to know that a game's program is called `FortniteClient-Win64-Shipping.exe` to turn a key off in it.

**Cost.** The list comes from the app index plus programs with a window open when Settings opens. Apps in the index with no program path, which are most Microsoft Store apps, aren't offered unless they're running as their own program. A UWP app such as Calculator runs inside `ApplicationFrameHost.exe`, so it can't be excluded by name at all, which was already true of the typed lists.

## Vim keys in the launcher

**Decision.** Three settings, in `launcher.keyboard`: Standard, Vim keys with Alt, and Full Vim. Standard stays the default. In Full Vim the launcher opens in normal mode with a block caret and an indicator in the footer. `i`, `a`, `I`, `A` and `/` start typing, and Esc stops. `j` and `k` move through results.

`h` goes back and `l` runs the selected result, as in file managers with Vim keys, rather than moving the caret. The query is one short line and the results are what you're navigating, so that's where the keys earn their place. `0`, `$`, `w`, `b` and the arrow keys move the caret.

**Why.** The owner asked for both. Commands are read from typed characters rather than key codes, so `:`, `?` and `$` work on any keyboard layout.

**Cost.** `l` runs something where a Vim user might expect the caret to move. It applies only to the launcher: notes are still a plain text box.

## Benchmark gate allowances

**Decision.** The regression gate fails at about 15% over a checked-in baseline, with absolute allowances for very small values.

**Why.** Without allowances, a metric of 0 or a few microseconds fails from noise alone, as the first version did. The gate was checked both ways: it passes on a rerun and fails when a baseline is tightened.

**Cost.** A regression below the allowance goes unnoticed, and search over 100,000 items can fail once on a busy machine, which is why one rerun is the documented response.

## Injected keys are ignored by default

**Decision.** The running app ignores input injected by other programs unless `--accept-injected-input` is passed. Only the benchmark and feature suite pass it.

**Why.** Another program shouldn't be able to drive HyperKey by synthesising keys. A side effect, reported honestly below, is that no automated test exercises a physical key press; the owner's own use on 2026-11-06 is the first physical check.

## Password managers go through their own command-line tools

**Decision.** 1Password and Ente Auth are reached through `op` and `ente`. Orbit runs them with arguments passed directly and no shell, reads their answers, and shows them. Item names stay in memory for up to ten minutes and are dropped on lock and under memory pressure. A value is fetched only when chosen, wiped from memory when it's been copied, and never logged.

**Why.** Each of them already has the hard parts: the vault, the login, and for 1Password the approval prompt. Ente's newer Rust CLI (`ente auth code list` and `view`) reads codes from its own encrypted store, so Orbit needs neither a plain-text export, as Raycast's Ente extension does, nor its own storage. Any Orbit copy of a secret would be a new thing to get wrong.

**Cost.** Each tool has to be installed. The Install button does that, and only when pressed. It's the one thing in Orbit that reaches the network: it starts Windows Package Manager for 1Password, or a PowerShell script that downloads Ente's release from GitHub and checks it against the release's `SHA256SUMS`. Ente's winget package is the old Go tool, which lacks `auth code`, so winget isn't used for it. Orbit itself still has no network code.

## Copied secrets are marked, and clear themselves

**Decision.** A copied password or code carries `ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory` = 0 and `CanUploadToCloudClipboard` = 0, and clears after 30 seconds unless something else has been copied since. It also clears on lock and on quit. A username carries the marks but doesn't clear.

**Why.** Those are the formats Windows documents for this. Clearing only if the clipboard sequence number hasn't moved means Orbit never throws away something the user copied later.

**Cost.** A clipboard tool that ignores the marks can still see the value. Nothing can prevent that from the outside.

## The launcher stays open while a tool is asked

**Decision.** While `op` or `ente` is being asked, losing focus doesn't close the launcher. It also stops being topmost, so an approval prompt can appear above it, and takes focus back when the answer comes, unless that took over 20 seconds. Esc still cancels, and a value that arrives after that is thrown away.

**Why.** The launcher normally closes the moment it loses focus, and 1Password's approval prompt takes focus. Closing there would look like the feature had simply stopped.

## Glass with a dark tint

**Decision.** The launcher draws premultiplied alpha over the acrylic blur from `SetWindowCompositionAttribute`, with a real tint passed to it, because Windows draws a nearly clear tint as solid black. The documented system backdrop looked flat grey with no colour from behind it, so it isn't the default. It's on by default with a Settings switch, and falls back to a solid colour when Windows has transparency effects off, in high contrast, or in a remote session.

**Why.** The owner asked for the feel of Raycast's Windows and macOS looks, which depend on seeing the desktop through the window. Only the look was taken: Orbit's name, logo and layout details are its own.

**Cost.** See [PERFORMANCE_BUDGET.md](PERFORMANCE_BUDGET.md).

## The launcher's text comes from DirectWrite

**Decision.** The launcher's text is laid out by DirectWrite, which returns how much of each pixel a run of letters covers, and that's blended into the same CPU-drawn buffer as everything else. Direct2D and a GPU surface aren't involved. Segoe UI Variable is asked for its exact weight and optical size where Windows allows that. The Settings, note and snippet windows still use GDI.

**Why.** The owner judged the look lacking once they saw it on their own screen. GDI puts letters on whole pixels and hints them to fit, so it couldn't match the type in the Raycast reference images, however the layout changed. DirectWrite also brings font fallback and right-to-left layout that GDI's single call didn't.

**Cost.** One more system DLL in the process and a font lookup on first use. See [PERFORMANCE_BUDGET.md](PERFORMANCE_BUDGET.md).

## The typeface is Geist, built in

**Decision.** Orbit's text is Geist Sans, the interface typeface. Orbit's copy has its `head.unitsPerEm` lowered from 1000 to 971 so it draws 3% larger, as large as Inter. It is built into `orbit.exe` and never installed on the system. GDI (Settings, forms, notes) gets it from `AddFontMemResourceEx`, private to the process, and checks with `GetTextFaceW` that "Geist" really came back. DirectWrite (the launcher) reads the same bytes as an in-memory font collection and asks it for exact weights. If either can't load it, that side falls back to Segoe UI Variable, then Segoe UI. Letters Geist lacks still come from Windows' fallback fonts. Its licence (SIL Open Font License 1.1, with no reserved font name) ships as `Geist-LICENSE.txt` and is in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

**Why.** The owner chose Geist for Orbit's interface on 2026-11-07.

**Cost.** About 165 KB more in the exe. Geist is a little wider and taller than Segoe, so the Settings page list and window are 12 px wider, and a page's title sits 2 px closer to the line under it.

## The launcher shrinks to fit its results

**Decision.** The window is as tall as its rows, up to the row limit in Settings. Its top stays where it is and only the bottom moves. A Settings switch keeps it at full height for anyone who prefers that.

**Why.** Two results in a full-height window left a large dark gap, which was the first thing the owner's screenshot showed.

## Esc clears before it closes

**Decision.** With text in the search box, Esc empties it and the launcher stays open. With an empty box it goes back or closes, as before. In full Vim mode, Esc while typing still goes to normal mode first. While a password or code is on its way, Esc cancels that straight away, whatever is typed.

**Why.** The owner asked for it. Retyping is more annoying than one extra key press to close.

## macOS feel uses Alt, and replaces Alt+Left

**Decision.** With the option on, Alt+Left and Alt+Right go to the ends of the line, Alt+Backspace deletes to the start, Alt+Q sends close to all of the front app's windows and Alt+H minimizes them. It's off by default, runs in the existing hook, stays out of games and remote sessions, and has a per-app list.

**Why.** The owner moves between a Mac and this PC. Alt sits where Cmd does.

**Cost.** Alt+Left is Back in every browser and File Explorer. People who want that keep it by listing those apps. Quit is `WM_CLOSE`, not a kill: an app can still ask about unsaved work, and a tray app keeps running. Windows has no equivalent of a Mac's hide, so hide means minimize.

## Clipboard images are on once history is on

**Decision.** `clipboard.capture_images` now defaults to true. Clipboard history itself is still off until turned on, as the brief requires.

**Why.** The owner expected images to be included. People who turn on clipboard history mostly expect it to hold what they copied, and images are subject to the same exclusions and a size cap. Settings saved before this keep the value they had.

## Ctrl+K is a small menu over the list

**Decision.** Ctrl+K and the Orbit logo open a small menu above the footer, with its own search. The results stay in place behind it, and closing the menu restores them without another search. A click outside only closes it, and doesn't run what's under the pointer. The clipboard preview still uses the full list, because it needs the room.

**Why.** The owner asked for the menu to work as it does in Raycast, instead of replacing the whole list.

## A layered launcher over a separate blur plate

**Decision.** The launcher draws its own antialiased corners and shadow into a layered window. A click-through plate window below it holds the blur. Glass is less see-through than before: the panel covers 214 of 255 in dark and 224 in light.

**Why.** The owner asked for less prominent glass and rounder corners. Windows' own rounded corners stop at a small fixed radius, and a layered window can't take the acrylic blur itself, so the two jobs need two windows.

**Cost.** One more window to keep in step, more pixels to compose at each frame, and a larger window to clear. Show time and memory have to be measured again. The plate's blur and clipping haven't been seen on a real screen yet, and if they don't hold up the fallback is an opaque panel.

## The emoji list comes from Unicode's data

**Decision.** The list is `crates/orbit-core/data/emoji.tsv`, 1,609 emoji generated from Unicode's `emoji-test.txt` (Emoji 15.1) and the English keywords in CLDR's `en.xml`. Skin tone variants are left out to keep the grid short. Country flags are left out because Windows draws them as two plain letters. Both are Unicode-3.0 licensed: see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). Windows' colour font draws the glyphs, so newer emoji can show as empty boxes on older Windows versions. After the emoji come five groups of plain symbols Orbit adds by hand: Keyboard (⌘ ⌥ ⇧ and the rest of the Mac keys, then the characters on the keys, such as % # and `), Maths, Arrows, Currency and Punctuation. They are drawn as type in the text colour, so × looks like a multiplication sign rather than a purple emoji tile: in Geist where it has the symbol, with each set of keys and of arrows from one font (Segoe UI Symbol) so a row is one design; each font's capitals matched to Geist's height; centred by their ink on whole pixels, with marks such as quotes, `^` and superscripts keeping their height against the capitals; and their strokes measured and brought into line, thin outline keys such as ⇧ thickened and heavy ones such as ↩ left at regular weight.

**Why.** It's a fixed table with no network access or extra font, read only while the list is open.

## The launcher's hotkey can stand aside

**Decision.** The launcher's hotkey has a per-app list and a game setting, separate from HyperKey's. The game setting is on by default. Orbit releases the hotkey while such a program is in front, so the program really receives the key. See [SHORTCUT_SEMANTICS.md](SHORTCUT_SEMANTICS.md).

**Why.** The owner asked for the same control they have on HyperKey, for the main trigger. Alt+Space does something in many games, and the brief says Orbit must not interfere with them.

**Cost.** A game that goes fullscreen after coming to the front loses one press: nothing announces the change, so Orbit only finds out when the key is pressed. A second start of Orbit, or the tray icon, still opens the launcher while the hotkey stands aside.

## Settings save as you change them

**Decision.** The Settings window has no Save or Cancel. Switches, drop-downs and lists save at once. Numbers are drop-downs of sensible values, and a value set by hand in `settings.json` is offered as well, so opening Settings never changes it. The launcher's shortcut and each hotkey are recorded by pressing keys, so neither can hold something invalid. Only the hotkey tables, edited as text, can. They keep their last good value, show the problem beside them, and hold nothing else back. Closing with one showing warns once, and closing again leaves that text unsaved. "Saved" appears only after Orbit reports that the file was written, and a failed write stays on screen in red. Esc saves and closes. Enter presses a focused button or switch, and otherwise only saves, so it doesn't close anything. Holding Enter or Esc counts as one press. The forms for one snippet, quicklink or command keep their Save button, because each of those is a new item being finished.

**Why.** The owner asked for it, and it's how the launcher's own settings changes already work.

**Cost.** There's no way to back out of a change except changing it back. Changing the appearance rebuilds the window, because its controls take their colours when they're made. It stays in the same place, on the same page.

## Quicklink icons are fetched, and on by default

*Partly replaced by "Quicklink icons come from internal sites too, and a missing one is asked for again", at the end: what's asked, where Orbit may go, and that "no icon" is no longer kept.*

**Decision.** Orbit asks each quicklink's own website for its icon, once, and keeps the answer. The switch for it, "Show website icons", is on by default. Only the link's own site is asked, by host, with no cookies or Windows sign-in, and an icon named on another site is refused. A redirect the site itself gives for its icon is followed once, to a public HTTPS address, which is how Gmail gets its icon from Google's file server. Local and private addresses are never asked. See [PRIVACY.md](PRIVACY.md#quicklink-website-icons).

**Why.** The owner asked for icons like Raycast's, and chose on by default with a way to turn it off. The brief asks for no background network activity unless the user has turned it on, so this is a deliberate exception made by the owner. It's kept as small as it can be: no icon service, which would learn every link, and no refreshing.

**Cost.** Orbit is no longer free of network code. Some sites name their icon on another domain and get the plain link symbol. An icon that's only given as SVG is drawn with Direct2D's SVG support, which handles most site icons but not every SVG feature.

## Quicklinks can ask for more than one thing

**Decision.** Any `{name}` in a quicklink's address is a box to fill in, and `{name=text}` gives it a default. `{query}` is one of them, shown as "Search". Choosing such a link shows its boxes in the search bar. Tab and Shift+Tab move between them, and Enter opens the link, or goes to a box that still needs filling. Typing the alias first fills them in order, a word each, with the last box taking the rest. Values are percent-encoded, with a space as `%20` before the `?` and `+` after it. Values aren't remembered. A search link no longer needs an alias, because choosing it asks for the search.

**Why.** The owner asked for quicklinks with their own parameters. Writing them in the address keeps the settings format unchanged and works in the text editor for links too.

**Cost.** Braces holding a name are always a box, so an address that really contains `{word}` can't be saved as it is. Braces around anything else, such as `{}` or JSON, are left alone.

## A quicklink's blank can change what's typed into it

**Decision.** After a `|`, a blank can say what to do to what's typed before it goes in the address: `{order|drop-first:2}` turns 6010712 into 10712. There are 18 changes. Drop or keep the first or last characters. Take off a start or an ending, only when it's there. Remove some text everywhere. Keep what's before the first or after the last of some text. Keep only the digits. Remove the spaces. Turn spaces into dashes or underscores. Lowercase or uppercase. Drop leading zeros, or pad with zeros to a number of digits. Leave symbols as they are, so `owner/repo` isn't encoded as `owner%2Frepo`, though a space or a quote still is. Letters a change looks for match whatever their case. A blank can have several changes, done in order (`{id|digits|drop-first:2}`), and its default goes through them too. In the launcher's quicklink form, each blank in the link gets its own line under it. A drop-down picks the change, with an example of each, and a box beside it takes the number or text when the change needs one. Picking and typing there rewrite the link, and typing in the link moves the lines to match. A blank with several changes says them in words, and picking one replaces them. The note under the form says what each change does. A change Orbit doesn't know, or one missing its number, can't be saved. Raycast's `uppercase`, `lowercase` and `raw` come over on import.

**Why.** The owner asked for it. At work, an order number such as 6010712 was pasted into a link that wanted it without the 60, and the 60 had to be taken out by hand each time. They asked for more kinds of change than that one.

**Trade-off.** `|` can no longer be part of a blank's default. The form has room for one change per blank; several have to be typed into the link. A form with more than two blanks makes the launcher taller while it's open.

## The clipboard shows a preview beside its list

**Decision.** Clipboard history shows its list on the left and, on the right, the selected item with its details: where it was copied from, what it is, its size or counts, and when. The launcher keeps its width, and the clipboard always gets its full height. Only the selected item's content is loaded, on the data thread, and it's let go when the launcher hides. Pictures are scaled to fit once, never enlarged.

**Why.** The owner asked for Raycast's layout, which shows far more of a copy than a single line could.

**Cost.** Titles in the list are shorter. Windows doesn't say where a copied picture came from on disk, so only copied files have a location.

## Menus fit the launcher

**Decision.** A menu, such as Ctrl+K's, takes about 70% of the room between the search box and the footer, and scrolls for the rest. A short list keeps the launcher tall enough for a three-row menu, so opening or closing a menu never changes the launcher's height.

**Why.** The owner saw the launcher grow and shrink as menus opened, and asked for menus that don't reach the top.

**Cost.** A search with one or two results leaves some empty space below them.

## Quicklinks and snippets are made in the launcher

**Decision.** Creating or editing a quicklink or a snippet happens in the launcher itself, as a form under the search bar: a label and box per field, Tab and Shift+Tab to move, Enter to save (Ctrl+Enter in the snippet's own box, where Enter starts a new line), and Esc to cancel. Problems show in red under the field they're about. Settings' New and Edit buttons open the same form, and the launcher hides again when it's done. A form left open when the launcher hides comes back if the launcher is shown again within five minutes.

**Why.** The owner asked for these to be made inside the main popup rather than in extra windows.

**Cost.** The snippet's box is drawn by Orbit over a hidden edit control, so a click focuses it but doesn't place the caret, and Up and Down move by written lines, not wrapped ones. Commands, which need a file picker, and notes, which are long documents, still open their own windows. A snippet's description, category and favourite aren't in the form; they're kept as they were.

## Quicklinks open files and folders, with a chosen app, and fill themselves in

**Decision.** A quicklink's Link can be a website or a file or folder path, and its "Open with" can be any app in the index, or the usual one. A new quicklink fills in its Name, Link and Open with from the window you were in: the page in a browser, the folder in File Explorer, or the file an app has open when its title names one of Windows' recent files. It only fills a form nothing has been typed in yet.

**Why.** The owner asked for quicklinks to apps, and for Create Quicklink to suggest the open site, folder or file.

**Cost.** Reading a browser's address bar takes 70 to 220 ms on the owner's PC, off the UI thread. Apps whose title doesn't name the file, or whose file isn't in Windows' recent list, only get Open with filled in.

## The app list follows installs as they happen

**Decision.** The app index is rebuilt whenever the Start Menu folders change or Windows' package catalog reports a packaged app installed, updated or removed. Both are events the watcher thread sleeps on; there is no polling. Each start also runs the indexer once, at idle priority, for anything installed or removed while Orbit was closed; the saved list is used until it finishes. It runs on battery too, at idle priority. Only when memory is nearly full does it wait, until the launcher is next shown. Apps that are themselves uninstallers, such as Revo Uninstaller, are kept; only "Uninstall Foo" entries and programs named like `unins000.exe` are dropped.

**Why.** The owner found apps missing until Orbit restarted. Store apps never touch the Start Menu folders, and a change on battery used to be dropped until the next start. A start used to reindex only when the list was over a day old, so an app installed while Orbit was closed could stay missing for a day.

**Cost.** One short indexer run per install. The package catalog is a WinRT API, which adds a little to the build.

## Action menu keys work from the list

**Decision.** Every key shown in an action menu also works with the menu closed: Ctrl+Enter opens a new window, Ctrl+Shift+Enter runs as administrator (as in Start and Run), Ctrl+Shift+E opens the file location, Ctrl+Shift+F adds to or removes from favourites, Ctrl+Shift+Up and Down move a favourite, Ctrl+Shift+A sets an alias, Ctrl+Shift+H hides, Ctrl+E edits, Ctrl+Shift+P pins and Ctrl+Shift+Del deletes. The keys come from the menu's own entries, so the menu and the keys can't disagree.

**Why.** The owner asked for keys on these entries, with Ctrl+Enter for a new window and another key for administrator. Alt+Enter was suggested; Ctrl+Shift+Enter was chosen because Windows already uses it for administrator.

## The see-through blur takes the launcher's exact shape

**Decision.** The blur behind the see-through launcher is a composition visual (a host backdrop brush clipped to a rounded rectangle with the launcher's 22 px corners), in its own window that Windows doesn't round. If the compositor can't make one, Orbit falls back to Windows' own backdrop, set 6 px inside the launcher.

**Why.** Windows rounds a window's corners by 8 px at most. The blur's window either showed square-ish corners behind the launcher's round ones, or, pulled in to hide them, left an unblurred strip around the edge that the owner saw at the top corners.

**Cost.** A dispatcher queue on the UI thread and the WinRT composition bindings in the build. The brush is only blur; the launcher draws its own tint over it as before.

## Formatted copies keep their formatting

**Decision.** When copied text comes with HTML or RTF, clipboard history keeps those beside the text, and pasting it from history puts all three back. Formatted items also offer "Paste as plain text" (Ctrl+Shift+Enter). Links, pictures and files offer Open (Ctrl+O): a link in the browser, a picture in the default image viewer from a `.png` copy, and a single file or folder with its own program. Programs and scripts copied as files are never opened; their folder is shown instead.

**Why.** The owner asked to paste formatted items as plain text and to open pictures and links from history.

**Cost.** `clipboard.db` grows by the formatted copies, capped at 4 MB each.

## Settings shows its window before its pages

**Decision.** The Settings window appears, painted in the sidebar colour, as soon as its frame exists, and the pages are built into it after that. The lists that need the app index (the hotkey and quicklink app pickers) are filled on a background thread and refresh when it finishes. Drop-downs are filled with redraw off.

**Why.** The owner found Settings slow to open: about 200 ms the first time and 100 ms after. Building every page took about 230 ms on this PC before the change and about 106 ms after, measured with temporary timing marks that have since been removed. The window now appears before that work, not after it.

**Cost.** For a moment the window can show without its pages, and an app picker can be empty until the app list arrives.

## Settings can take any item out of search, and give it an alias or a hotkey

**Decision.** A Search page in Settings lists everything the launcher can find (Orbit's own commands, apps, quicklinks, your commands and integrations), grouped, with a filter box. Each row has an alias, a hotkey and a switch, in columns, as Raycast's extension list has. A switch that's off hides that item from search; the item itself is kept, and it comes back when the switch is turned on. It uses the same `hidden` list as "Hide from search" in the action menu, so either place can undo the other.

A click on the alias opens a box over it: Enter keeps it, Esc puts it back, and an empty one removes it. An alias is one word, and two items can't share one. A quicklink or command keeps its alias in itself, as its own form does; anything else keeps it in the list of aliases. A click on the hotkey listens for keys in the row, with the same rules as the Hotkeys page (and its question before taking keys something else has); Backspace removes it. From the keyboard, Left and Right move between alias, hotkey and switch, and Enter or Space changes the one that's lit; Delete clears an alias or a hotkey. Commands that ask before they act, such as Shut Down, can't have a hotkey, as on the Hotkeys page. The page is built the first time it's opened.

**Why.** The owner asked for the same per-item on and off that Raycast offers, and then for aliases and hotkeys in that list, editable there.

## Settings has its own title strip and a sidebar

**Decision.** The Settings window has no Windows title bar. Its own strip across the top drags it and has Minimize and Close; Windows still gives it a shadow, rounded corners, snapping and a taskbar button, because it is a normal window that tells Windows it has no frame. The page list sits on a rail a shade off the page, under a "Settings" title, with each page's symbol on a rounded square of its own colour, as macOS's System Settings has, and the version at its foot. Each page opens with a larger square, its name, and a line on what it's for. Rows have their name, a line under it saying what it does, and their control at the right, centred on both. A choice of two to five short options is shown side by side, with the chosen one raised, when it fits; otherwise, and in high contrast, it stays a drop-down. Colours avoid orange, and in high contrast the squares use Windows' own colours.

**Why.** The owner asked for Orbit's settings to look this way.

**Cost.** A frameless window draws its own Close and Minimize. Developer previews keep Windows' frame and are cut to the inside, because an off-screen capture of a frameless window leaves some of its controls out.

## HyperKey has a mark of its own

**Decision.** Wherever keys are shown as caps, in the launcher and in Settings, the Hyper key is a square cap with a filled bolt instead of the word "Hyper", the same bolt that marks the HyperKey page. It is drawn as a shape rather than taken from a font, because the icon font only has the bolt in outline, which is too thin at cap size. Prose, such as "Hyper+V is bound more than once", still uses the word. The prompts for a new hotkey ask for "the keys you want" and give a shortcut such as Ctrl+Alt+K first, so they no longer read as if HyperKey were the only way.

**Why.** The owner found the word on the caps unattractive, and the old prompt ("Hold Caps Lock and press a key") implied Caps Lock was the only way to make a hotkey.

## Currencies convert at the European Central Bank's daily rates

**Decision.** The launcher converts money, as in "123 euro in pounds", "£50 to usd" or "100 usd = yen", using the European Central Bank's daily reference rates: about 30 currencies, one public file of about 2 KB, no account or key. The rates are fetched only when a conversion is typed and the kept copy is missing or more than 12 hours old, on a low-priority thread, and kept in `exchange-rates.xml`. Each answer shows the day of its rates, and Enter copies the number. There's no fetch at start and no timer. Reading a query is a few string checks that give up at the first thing that doesn't fit, so typing anything else costs nothing measurable, and the kept file is read once, at the first conversion. "Convert currencies" on the General page turns it off and deletes the file. Words that also mean something else, such as "real" or "peso", aren't taken as currencies.

**Why.** The owner asked for it, without a cost to performance.

**Cost.** A second kind of network request, documented in [PRIVACY.md](PRIVACY.md#exchange-rates). The bank's rates are set once each working day, so they're reference rates, not live market prices, and currencies it doesn't publish, such as the Russian rouble, aren't offered. Windows only for now.

## The list runs on under the footer and fades out

**Decision.** When there are more results than fit, the launcher's list doesn't stop at the last whole row with an empty band above the footer. The rows carry on under the footer and fade to nothing by the launcher's bottom edge, so the row past the end shows faintly between the footer's pills. The fade starts where the last row that can be chosen ends, which section titles move, since they're shorter than rows. Only the rows above the fade can be chosen, scrolled to or clicked, exactly as before; the faded ones are a hint that the list goes on. The fade blends the drawn rows back toward a copy of what was under them, on a strip about a footer tall, so it costs a few tens of thousands of pixel mixes a frame. With "Shrink to fit results" the launcher is only as tall as its rows, so there's nothing to fade.

**Why.** The owner asked for the results to continue to the bottom and fade out, rather than leaving the space empty.

## Weather is a view of its own, from Open-Meteo

**Decision.** Typing "weather", or "weather" and a place, offers the weather, and Enter opens it in place of the list: the temperature now with what it's like, today's high and low, feels-like, wind and humidity; the next 24 hours every three hours over a faint curve of the temperature; and seven days, each with its low-to-high range on one bar scaled to the whole week, coloured from blue when cold to amber when warm, with the chance of rain when it's 20% or more. Typing another place and pressing Enter looks that up instead. The forecast comes from Open-Meteo, which needs no account or key, is free for non-commercial use under CC BY 4.0, and is credited in the footer. A place's name is sent to find it, and then only its coordinates, rounded to about a kilometre, for the forecast. The last place found is kept so "weather" alone shows it. Fahrenheit and miles an hour are used where Windows is set to US measurements. The pictures are the system's colour emoji, drawn once at each size and dropped when the launcher hides. "Weather" on the General page turns it off and forgets the place.

**Why.** The owner asked to type "weather" and see it shown in Orbit.

**Cost.** A third kind of network request, documented in [PRIVACY.md](PRIVACY.md#weather), made only when the weather is opened and the forecast kept is more than 15 minutes old. Orbit doesn't find where you are by itself, so the first time you name a place. Windows only for now.

## Units can be written as words

**Decision.** Conversions accept common words and plurals as well as symbols: "123 pound to kilo", "2 kilometres in miles", "100 fahrenheit in celsius", "3 litres to pints?". The words are a fixed table that maps each to the unit's symbol, and the answer is shown with the symbol. A question mark or full stop at the end is ignored.

**Why.** The owner expected "123 pound to kilo" to work, since unit conversion needs nothing from outside.

## Percentages work as on a phone's calculator

**Decision.** "90% of 429" is 386.1, and "20% off 50" is 40. Adding or taking away a percentage works on what's before it: "429 + 10%" is 471.9, as Google and phone calculators have it, where it used to be 429.1. A percentage anywhere else is a hundredth ("2 * 10%" is 0.2), and % between two numbers is still the remainder ("10 % 3" is 1). "of" and "off" mean something only straight after a percentage, in any case.

**Why.** The owner typed "90% of 429" and got only a web search.

## Speed Test runs Ookla's Speedtest CLI

**Decision.** "Speed Test" in the launcher tests the connection against Speedtest.net, as the owner asked, and draws it where the list would be: download and upload as large numbers with a trace of each as it was measured, then ping, jitter and packet loss, and the server it used. Speedtest.net has no public interface for other programs, and Ookla's free Speedtest CLI is its own way to test outside a browser, so Orbit runs it with no window and reads the progress it prints, about four lines a second, while the test runs. The first time, the launcher shows Ookla's terms and asks for Enter before anything is installed or run. If the program is missing, Orbit installs it with Windows Package Manager. Opening the command starts a test, Enter runs another, and leaving the view stops one. Ctrl+K copies the results, opens the result on Speedtest.net, or opens Ookla's terms.

**Why.** The owner asked for a speed test using Speedtest.net, shown in full as the weather is.

**Cost.** Another program, not part of Orbit, installed from Ookla on first use, and Ookla's terms limit it to personal, non-commercial use. Ookla sees the IP address and keeps each result. The program prints addresses that Orbit never reads. Windows only for now.

## Calculator answers have a menu

**Decision.** A worked-out answer, whether a sum, a unit conversion or a currency, has a Ctrl+K menu like any other row. Enter copies the bare number ("3.6576", "102.60"), or with "Copy answers with formatting" on the General page, the formatted one, with grouped thousands and its unit or currency sign ("3.6576 m", "£102.60"). Ctrl+Shift+Enter copies whichever Enter doesn't. Ctrl+Enter types the answer, as Enter would copy it, into the window the launcher was opened over. Ctrl+S, for conversions, asks the same conversion the other way round. When the answer is the only result, it's drawn as a card instead of a row: the question on the left and the answer on the right, large, each with the name of its unit or currency under it ("Feet", "British pound"), an arrow between, and for money the day of the rate below. The card rounds to four decimal places; copying keeps every digit.

**Why.** The owner asked for a menu on conversions, then for paste on Ctrl+Enter, a setting for which form Enter copies, and Ctrl+S for converting back.

## Command tiles are lit like app icons

*Replaced by "Commands' icons are plain, or a style chosen in Settings", at the end.*

**Decision.** A command's tile is drawn the way an app icon is, so it sits well beside real ones. It uses two colours per command, light at the top left and deeper, a little shifted in hue, at the bottom right, with a soft gloss from above and an edge that catches light at the top and falls into shade at the bottom. A small shadow lifts it off the glass. The symbol is white and heavier than the font's own weight, with a faint shadow of its own. The Settings window draws the same tiles. High contrast keeps plain symbols. A see-through "tinted glass" tile was tried and looked washed out beside app icons.

**Why.** The owner found the flat tiles with thin symbols plain next to the app icons around them.

## Orbit draws its own symbols

**Decision.** The symbols on rows, tiles, menus and key caps are drawn by Orbit itself (`symbols.rs`), as a few strokes each on a 24-unit grid, rather than taken from the Windows icon font. Strokes are 2 units wide, or 2.4 on a tinted tile, and never thinner than a pixel and a quarter, so small ones don't go faint. They keep the icon font's code points, and anything Orbit hasn't drawn still comes from the font, though every symbol Orbit names is drawn: the test `every_symbol_orbit_uses_is_drawn` lists them. Extensions, Import and Check for Updates came from the font until the owner asked for the weak icons to be improved; Extensions is drawn as blocks with one being added, since a puzzle piece read as a mug when small. Settings uses the same symbols, in the same icon style, for its pages and extensions. In a Ctrl+K menu each action has a symbol for what it does: open is an arrow out of a box, a command opens with its own symbol, and copying a link, a reference or a branch name shows a link, a # and a branch rather than three copy symbols. Extensions name theirs with an action's `icon`; without one, the kind of action chooses. The test `each_action_in_a_menu_has_its_own_symbol` keeps the common menus free of repeats. Every corner is rounded, as the launcher's panels are: an outline of 14 units or more turns its corners on a radius of about 3.5 units, small blocks about 2.2, and a symbol drawn as points has its corners cut back and bent round (`soften`). Smaller than that reads as square at the 15 pixels a menu draws them. Symbols stay simple enough to read at that size: a keyboard is four keys and a space bar, not two rows, a gear has six teeth, and End task is a cross in a circle.

**Why.** The owner found the font's symbols too thin, in menus as well as on tiles. Later they found the Ctrl+K menus showed two symbols for five actions, a play triangle for anything opened or run and the copy symbol for every copy, and asked for each to say what it does. Then they found some still square and sharp next to the rest of the app, the folder and End task's cross most of all.

## End task is in a running app's menu

**Decision.** A running app's Ctrl+K menu has End task, which ends every process of that program at once, as Task Manager does. It has no key of its own, so it can only be chosen on purpose. File Explorer, which is also the taskbar, and Orbit itself are never ended. Windows refuses for apps running as administrator, and Orbit says so.

**Why.** The owner asked for End task in the action menu rather than a separate list of processes.

## The launcher can open on the main screen or a specific one

**Decision.** General has "Where the launcher opens", with an "Open on" choice: Active window (as before, and the default), Pointer, Main display, or Specific screen. Main display is whichever screen Windows marks as main, so it follows a change in Display settings. Only Specific screen shows a picture of the screens to pick from; the others fold it away. The picture lays them out as Windows does and numbers them as Windows does, from `\\.\DISPLAYn`. A picked screen is kept by Windows' path for that monitor on its connection, which stays the same between starts, and by the monitor's name. If the path isn't connected, the one monitor with that name is used, as when it moves to another port. If there's none, or two share the name, the launcher opens on the active screen and Settings says the picked one isn't connected. The screens are read once, then again only when Windows says they changed, so opening on a picked screen costs a lookup on the hot path, not a display query. A value for this setting that a later version wrote reads as the default, rather than damaging the whole file.

**Why.** The owner asked to pick the launcher's screen from a picture of the monitor layout, as Windows shows it, rather than from a drop-down. They then asked for the main screen as a choice of its own, and for the picture to show only with Specific screen.

## Window layouts move the window Orbit was opened over

**Decision.** Left, Right, Top and Bottom Half, Maximise, Almost Maximise (5% in from each edge), Centre, and Move to Next Display. They move the window that was in front when the launcher opened, or, from a hotkey, the one in front. They fit the work area, so the taskbar stays clear, and allow for the invisible resize borders Windows 10 and 11 put around windows. A window that covers its whole display without being maximised, such as a game or a full-screen video, is left alone.

**Why.** The owner asked for window layouts. Snap and Win+arrows do some of this already, but not centring, almost maximising or a hotkey per layout.

## System toggles

**Decision.** Toggle Dark Mode, Toggle Mute, Toggle Bluetooth and Toggle Wi-Fi. Dark mode writes the same two registry values Settings does, then tells open windows. Mute uses the speakers' own volume control. Bluetooth and Wi-Fi use Windows' radio interface on a thread of their own, since Windows answers in its own time. Each says what it did. There is no Do Not Disturb toggle: Windows has no public way for an app to change it.

**Why.** The owner asked for system toggles.

## Timer and stopwatch

**Decision.** Timer takes a time typed as "5", "5m", "90s", "1h 30m", "1:30" or "2 minutes" (a bare number is minutes, up to four days), from its own view or as "timer 5m" in the launcher. Its view is a ring that empties as it runs, with the time large in the middle and digits of one width, so it doesn't shuffle. Enter pauses and resumes; Ctrl+K adds a minute or five, or cancels. When it ends, Orbit beeps and Windows shows a notification. The stopwatch starts when first opened, and its ring goes round once a minute. Both keep going with the launcher closed. Neither ticks in the background: the timer sets one Windows timer for when it's due, and the launcher redraws once a second only while one of them is on screen. Times come from the wall clock, so a timer still ends on time after sleep. A running or paused timer is kept in `timer.json` in the data folder, so each copy of Orbit has its own, and carries on after a restart. One that ended while Orbit was closed is said once, at the next start, with when it ended.

**Why.** The owner asked for a timer. The rule against high-frequency timers is why the stopwatch shows whole seconds. A timer that ends without a word is worse than one that ends late.

## Pick Colour

**Decision.** Pick Colour hides the launcher, takes one still picture of every display and shows it over them, with a magnifier beside the pointer showing the pixels around it, the one being picked outlined, and its hex. Click, Enter or Space picks; Esc, a right click or switching away cancels; the arrows move a pixel at a time, or ten with Shift. The launcher then shows the colour large with its HEX, RGB and HSL: Enter copies the hex, Ctrl+Enter the RGB, Ctrl+Shift+Enter the HSL. The picture is never kept.

**Why.** The owner asked for a colour picker. A still picture keeps the magnifier from picking itself, and needs no timer.

## Orbit installs itself, with Orbit Setup

**Decision.** Each release has two files, and both are the same orbit.exe. `Orbit-<version>-Setup.exe` has "setup" in its name, which makes it Orbit Setup: a window of Orbit's own in Settings' look, with the steps on a rail beside the page. It installs for the current user into `%LOCALAPPDATA%\Programs\Orbit`, so there's no admin prompt, and adds a Start menu shortcut, a desktop shortcut if asked (off by default), the same sign-in entry Orbit's "Start Orbit when I sign in" switch writes, and an entry in Settings → Apps under the AppId 1.0.0's installer used. Then it starts the installed Orbit, which opens the same window in the same place and carries on with Import, Shortcut, Extensions and Done; Setup closes once that window is up. Installing over an older version keeps the earlier choices, skips the welcome steps, and ends on Done. Before replacing or removing Orbit, Setup asks the running Orbit to quit, as `orbit --quit` does. Settings → Apps runs `orbit.exe --uninstall`, which works from a copy in the temp folder so the installed exe can be deleted. It removes the sign-in entry and the shortcuts only if they point at the installed copy, and asks before deleting the data, keeping it by default. `/VERYSILENT`, `/SILENT`, `/S` or `--silent` install, update or remove without a window, keeping the earlier choices and the data. Installing over 1.0.0 takes over its Inno Setup entry and removes its uninstaller. `Orbit-<version>-Portable.exe` keeps its data in an `Orbit settings` folder beside itself, because "portable" is in its name, and its first start opens the same window at Welcome, without the install steps.

**Why.** The owner asked for a setup app like Raycast's and Wox's, where installing leads straight into setting the app up. An Inno Setup wizard can't do that: it can't read what other launchers keep, try a shortcut, or install Everything and the tools 1Password and Ente Auth need. With Setup being Orbit itself there's one file to build and nothing else to install, and the steps after installing run inside the Orbit that owns the settings and data, so nothing is written behind its back and the same Import page opens from Settings → Data. The cost is that what Inno Setup did is now Orbit's to keep working. Unit tests cover the version comparison, the silent flags and the exe's version resource; installing and removing change the registry and the Start menu, so `scripts/test-install-windows.ps1` tests them without a window, in a sandbox in the temp folder, and puts back the registry values it touched.

## Import reads what other launchers keep

**Decision.** The Import page lists the launchers Orbit finds on this PC: Raycast, Flow Launcher, Wox 1 and 2, PowerToys Run, Command Palette and Keypirinha. Each row says what would come over and what has no place in Orbit. Their files are only read, and Wox 2's database is opened read-only. Raycast keeps its data encrypted with a key Orbit doesn't have, so for Raycast Orbit reads its Settings & Data export instead, asking for the passphrase it was made with, and finds the newest one in Downloads, Documents or on the desktop. Quicklinks are merged into the settings by the launcher; snippets and notes go through the same import as an Orbit export, in one transaction. Orbit only adds: a link to an address it already has is skipped, an alias it already uses is dropped from the link, and a snippet keyword another snippet has is dropped from the snippet. A launcher's hotkey is offered on the next page, not taken. The details are in DATA_PORTABILITY.md.

**Why.** The owner asked for an import "that actually works". The old one took only Orbit's own files. Reading exports rather than Raycast's database means Orbit never touches another app's secrets, and an import that only adds can be run twice, or on top of what someone set up by hand, without losing anything.

## Extensions are programs that answer in JSON

**Decision.** An extension is a folder with `orbit-extension.json` and a program in any language. Orbit starts it when one of its commands is first used and sends it one JSON message per line on standard input; it answers with lists of items and actions on standard output. Each program has its own reader and writer threads, so a slow or stuck one never holds up the UI thread, and sits in a job object that ends it when Orbit ends. It's stopped a few minutes after the launcher was last used. Added extensions start switched off, and Settings shows what each one will run. An extension's actions are a fixed set (open, reveal, copy, paste, callback, set the query), and `open` refuses schemes that run code. docs/EXTENSIONS.md is the reference.

**Why.** The owner asked for an extensions system. A process with a line protocol lets an extension be written in anything, keeps a crashing one out of Orbit's process, and costs nothing until it's used. The first version brief left plugins out to keep Orbit small; this keeps that, as there's no scripting runtime inside Orbit.

## File search goes through Everything

**Decision.** File search is built into Orbit, as its Everything extension, and asks voidtools' Everything, which already keeps an index of every file name on the PC. Orbit talks to the running Everything the way voidtools' SDK does, with `WM_COPYDATA` messages to its window, on a thread of its own, and ships no part of it. Typing "everything" finds its command, which opens a search of files; given an alias, that alias and a space search straight away. A few files can also show under other results. If Everything isn't installed, Orbit offers to install it with Windows Package Manager; Everything's own installer asks for permission once, because it reads the drives' file tables.

**Why.** The owner asked for an Everything extension. Building an index of our own would mean a service, a driver or rescanning the disk, all of which Orbit avoids. Everything is fast, free, widely installed, and keeps itself up to date, so Orbit's file search costs one message per keystroke.

## Settings has a search

**Decision.** A "Search settings" box sits under the Settings title, at the top left. Ctrl+F goes to it from anywhere in the window, and so does /, except in a text box where / is typed; neither does anything while a shortcut is being recorded. While the box has text, a list of what matches takes the page list's place: pages first, then settings, each with its page's square and where it is, and a long name wraps rather than being cut off. Up and Down move through it, Enter opens the page, scrolls to the setting, outlines its row for a moment in the accent colour and puts the focus on its control, so Space can change it. A click does the same without moving the focus. Esc clears the search before it closes the window. The search reads each row's name, the line under it, its page and heading, a drop-down's choices, and a few other words people use (theme, monitor, startup). The pages tell the search what's on them as they're built, so it can't fall out of step with them.

**Why.** The owner asked for a search in Settings, in the top left, opened with Ctrl+F or /. Settings has ten pages, and many settings are found more easily by a word than by guessing the page.

**Changed (2026-11-30).** Settings has no title now, so the box is the first thing in the page list, and what it finds is shown with plain symbols instead of coloured squares. See "Settings is quiet".

## What comes with Orbit is extensions too

**Decision.** Everything, 1Password, Ente Auth, Weather, Speed Test, GitHub and AI Usage (since removed, below) are listed on the Extensions page with any from folders, each with a switch, in place of the old Integrations page and the General page's weather switch. Turning one off removes its commands from the catalog, keyword jumps and Settings' Search page, and stops anything of it that runs. GitHub and AI Usage are off until turned on. Their ids are reserved, so a folder extension can't take one. GitHub and AI Usage answer in Orbit's own process, on a thread, with the same items, actions and messages a folder extension sends, so the launcher draws and handles them the same way. Items may carry up to three meters, which AI Usage uses. Every command, built in or from a folder, can have an alias and a hotkey. For a command that opens a list, and Everything, the alias is its keyword, set on the Extensions page, the Search page or with Set alias in the launcher.

GitHub goes through GitHub's own `gh`, never a token of Orbit's, and when `gh` has its own sign-in it is run without `GITHUB_TOKEN` and `GH_TOKEN`, since an old one in the environment makes every request fail. AI Usage reads Claude Code's and Codex's sign-ins and sends each only to its own service. It never renews them, because renewing would sign the app out, and when OpenAI doesn't answer it falls back to Codex's own session log.

**Why.** The owner asked for every extension to have aliases and hotkeys, for Speed Test and Weather to be extensions people who don't care about them can turn off, and for GitHub and AI-quota extensions like Wox's. One list of switches is easier to understand than features spread over three pages, and a feature that's off costing nothing keeps Orbit light.

## Things left out on purpose

No embedded web server, driver or privileged daemon, as the brief requires. It also ruled out AI and cloud sync; the owner later asked for both, and each is off until it's set up, with a key or a server of the user's own (below). There was no plugin framework in the first version either; 1.1 added extensions as separate programs (above), with no scripting runtime inside Orbit. No periodic rescans: the app index is refreshed when asked or at start if stale.

## Orbit updates itself from its GitHub releases

**Decision.** About 10 seconds after it starts, and then once a day, Orbit asks GitHub's API for its latest release. When it's newer, Orbit downloads the file this copy installs from straight away, in the background, and keeps it only if it matches the size and SHA-256 GitHub lists for it. Then a notification says it's ready, and a click installs it; the tray menu, Orbit's menu in the launcher, "Check for Updates" and Settings → General have it too, so nothing is installed until the user says so. The installed copy runs the new `Orbit-<version>-Setup.exe` with `/VERYSILENT`: Setup closes Orbit as its own Quit does, keeps the earlier choices, and starts the new version with `--updated`, which says so in a notification whose click opens the release notes. The portable copy renames its running exe to `.old`, puts the new one under the same name, so shortcuts and its `Orbit settings` folder keep working, and starts it with `--wait-pid` and `--updated`. Any other copy, such as one built from source, downloads nothing and points to the release page. A daily look that fails stays quiet and is tried again an hour later. "Check for updates" on the General page turns the daily look off, and it's on by default.

**Why.** The owner asked for updates that look after themselves. Every 1.0.0 copy has no way of hearing about a new version, so from 1.1.0 on each copy finds its own. Downloading before asking means the click installs at once, and checking the digest means a file that was cut short or changed is never run. Setup already knew how to close Orbit, keep the choices and start it again, so the updater needs no installer of its own. The check is on by default, like the other look-ups on the General page, and sends nothing about the user: GitHub sees an IP address and that Orbit asked.

## Extensions are one table

**Decision.** The Extensions page starts with one table of every extension: its symbol, its name over one line on what it does, and its switch. Its commands have a row each under it, with their alias and hotkey changed in place, the same way as on the Search page; the next decision says when they show. A filter above it finds an extension by name or what it does, and a command by name or alias, beside "Add extension…". Under the table, a card for each extension holds only what it needs: a tool to install or sign in to, Everything's own settings, and what it sends. Everything has no keyword until it's given an alias. Typing "everything" finds it like any other command, and Enter opens the file search.

**Why.** The owner found the earlier page, a card per extension with a "Change…" button that went to the Search page, hard to use, and its buttons did nothing: the pickers' range of control ids took in every id after it. A single `f` keyword was also unlike everything else in Orbit, which is found by its name. One table puts what's on, and what each command answers to, in one place, and the cards are left with what can't be a row.

## Each extension in the table is an accordion

**Decision.** Every extension's row in the Extensions table starts with a chevron and opens and closes like an accordion: a click anywhere along the row but its switch, or Enter on its chevron, slides its commands out under it on a panel a shade off the card, each with its alias and hotkey, and the chevron turns to point down at them. This holds for an extension with a single command too, so no extension's own row has an alias or a hotkey. Turning an extension on opens it and turning it off closes it; one that's off can still be opened, with its commands greyed out, and pressing one says to turn the extension on. The slide takes 150 to 260 ms, longer for more commands, easing out, with the commands coming out one after another and fading in, and the page following one that opens past the bottom of the window. It's instant when Windows' animations are off. Everything starts closed; what's open stays open while Settings is, also when it rebuilds itself. Typing a command's name or alias in the filter opens its extension at once.

**Why.** The owner asked for each extension to expand and close, showing each of its commands with their hotkeys and aliases, as it's turned on and off. Before, an extension's commands showed whenever it was on, so a few extensions with several commands each made a long table, and one with a single command looked different from the rest. Closed by default, the table is a short list of what Orbit can do; open, each extension reads the same way. Raycast's extension settings work the same way, with the chevron at the start of the row.

## Commands' icons are plain, or a style chosen in Settings

**Decision.** Orbit's own commands show their symbol alone, in grey, and so do the pages and extensions in Settings. General → Appearance → **Command icons** offers three more styles: Coloured, the symbol alone in the command's colour; Grey tiles, the symbol on a grey square; and Tinted tiles, the symbol in its colour on a faint square of it. A choice is drawn at once in Settings, and in the launcher the next time it shows. Apps, files and quicklinks keep their own icons, and high contrast keeps its own squares whatever the choice. The lit, glossy tiles are gone. A style written by a later version reads as Plain.

**Why.** The owner found the glossy tiles too playful and wanted something simpler. Six looks were rendered side by side. The owner liked Plain best, and liked Coloured, Grey tiles and Tinted tiles enough to keep them as choices. Flat colour tiles were left out as hardly calmer than the glossy ones.

## Quicklink icons come from internal sites too, and a missing one is asked for again

**Decision.** Links to sites on your own network (local names, names with no dot, private addresses) have their icons asked for like any other. They're asked over HTTPS first and then plain HTTP, and their certificates aren't checked. Nothing is kept about a site that gave no icon: links without one are asked again when Orbit starts and when the launcher opens 30 minutes or more after the last time, and saving a link from its form asks its site again even if it has an icon. Orbit goes where a site sends it and loads icons the page keeps on another server, as a browser would, as long as that server is a public HTTPS address; never a private address that isn't the link's own site. It names itself `Mozilla/5.0 (compatible; Orbit)`, tries the usual icon addresses as well as the ones the page names, and reads an icon file whose pictures Windows can't read together one at a time. See [PRIVACY.md](PRIVACY.md#quicklink-website-icons).

**Why.** The owner found many quicklinks without icons on a work laptop, where most links are internal, and asked for internal sites to have icons too, and for "no icon" not to be remembered, so that a site that was down or out of reach is tried again, and editing a link fetches its icon afresh. Of 50 common sites, 33 had icons before; 44 do after. Most of the rest came from icons kept on a site's own file server (Discord, Dropbox, Asana), sites that redirect to another of their own domains (notion.so to notion.com, OneDrive to microsoft.com), sites that turn away a request naming only `Orbit`, and an icon file Windows wouldn't read whole (Trello).

**Cost.** Asking an internal site reveals its name to the DNS server of whatever network you're on, as opening the link would. On another network the same private name or address may be someone else's device, so a link with no icon yet could be given that device's icon until it's saved again. An internal site that needs your Windows sign-in still gives no icon, since Orbit never sends one: the sign-in could reach a device pretending to be the site. Not checking certificates is safe only because nothing in the request is secret and an icon is all that's read back. A site's file server now sees your IP address when its page names an icon there. Sites behind bot protection (cloudflare.com, openai.com), sign-in-only pages (Outlook, Google Calendar) and pages that set their icon by script (the Azure portal) still get the plain link symbol.

## AI Usage is gone, and GitHub's lists say where things stand

**Decision.** The AI Usage extension is removed, with its code, its card in Settings and its setting; a settings file that still has the setting loads as before. GitHub's issues and pull requests are asked for with one GraphQL query each through `gh api graphql`: the open ones that involve you and those closed in the last 14 days, which are shown under "Recently closed". A pull request carries up to two coloured tags, the most pressing first (Review requested, Conflicts, Checks failing, Changes requested, Draft, Approved, Checks running), and its symbol takes GitHub's colour for its state. A drop-down at the right of the search box, also opened with Ctrl+P, offers filters worked out from what was fetched: open ones only, yours, waiting for your review, needing attention, drafts, assigned to you, and each repository when there's more than one. It opens down from its button, with its search box at the top, rather than rising from the footer as the actions do. While any small menu is open, the footer keeps Back, since Esc closes the menu, and Ctrl+K is shown, lit, only for the actions it opened. Tags, a symbol's colour, sections and filters are part of the extension protocol, so a folder extension can use them too.

**Why.** The owner found AI Usage didn't work and wasn't much use, and asked for pull requests to show their status, such as a merge conflict, with a recently closed section and filters such as by project. Once they had it, they asked for a way to leave the merged ones out, and for Back to stay in the footer while a menu is open. The REST search Orbit used before can't say whether a pull request merges cleanly or how its checks went. Filtering what's already fetched costs no extra requests and keeps the drop-down's counts true.

## A pull request's number leads its title

**Decision.** In GitHub's pull request and issue lists, each row's number, "#128", comes straight after its symbol and just before its title, in the small face and the repository's grey, with no column: the title starts right after it. The repository no longer repeats it: the row reads "#128 Title  owner/repo · by someone". Typing a number still finds its row. The number is part of an item only in the lists Orbit makes itself, not yet in the extension protocol.

**Why.** The owner asked for the number on the left beside the symbol. In the repository text after the title, it was the first thing cut off when a title was long. Of the looks drawn for them (a column lining the titles up, the number in the state's colour, a tinted pill like the tags, right-aligned against the title, and this), they chose this one.

## A command's alias and hotkey can be set while its extension is off

**Decision.** On the Extensions page, a command's Alias and Hotkey can be changed while its extension is off. Giving one an alias or a hotkey turns the extension on, or, if its command-line tool is missing, says the setting is saved and which tool to install from its card.

**Why.** The owner tried to give 1Password's command a hotkey with 1Password off, and only got a note to turn it on first, which read as the setting not working.

## A click in a text box puts the caret where it lands

**Decision.** The launcher's boxes are drawn by Orbit over hidden edit controls, so a click is mapped to a place in the text with DirectWrite's hit testing, on the same layout the text was drawn with: in the search box, a quicklink's blanks, a form's fields (one line or several) and a menu's search. Dragging selects, a double click selects a word, and Shift+click stretches the selection. A line too long for its box only slides when the caret would leave it, so a click doesn't jolt it. Clicks used to be passed to the hidden control, which measured with its own font, and form fields only took the focus, with the caret at the end.

**Why.** The owner couldn't click into the middle of a quicklink's link to change part of it, and found the same in other boxes.

## Orbit's menu is about Orbit

**Decision.** The menu from the Orbit pill has Settings, Check for Updates, Help, Suspend Shortcuts, Restart and Quit, and shows them all without scrolling. Making a quicklink or a snippet, the emoji and the diagnostics are found by typing their names.

**Why.** The owner asked for a simpler menu, without the snippet and quicklink creation it had.

## Enter pastes an Ente code

**Decision.** Enter on an Ente Auth code types it into the window the launcher was opened over, as key presses, so the code never goes on the clipboard. Ctrl+Enter copies it, as Enter used to. Where it can't be typed, such as into an app running as administrator, it goes on the clipboard as a copied code does: kept out of clipboard history and cleared after 30 seconds, with a note saying so. 1Password still copies on Enter, since a password is often wanted somewhere other than where the launcher was opened.

**Why.** The owner asked for Ente's default to be paste, with copy as the alternative. Typing rather than pasting keeps the code off the clipboard, and is likelier to work in sign-in pages that split a code into six boxes, though that hasn't been tried.

## The launcher moves, but never makes anyone wait

**Decision.** The launcher fades in as it rises the last 8 DIPs into place (150 ms), and fades out quicker (110 ms). The selection glides from row to row (110 ms), in lists, menus and the emoji grid. A menu rises from the footer, or drops from its button (140 ms). One page cross-fades into the next (100 ms), and a menu fades as it closes. The bottom edge eases to its new height (150 ms). The rules that keep this from slowing anything down:

- What's shown changes at once. Keys, clicks and hit-testing act on the new state straight away, and only the picture catches up.
- It's there at once: the launcher shows at 30% on its first frame, and a menu at about 30% on its first frame and solid within about 30 ms. Moves ease out, fast at first.
- Gone is gone. As soon as the launcher starts to fade out, focus is back in the app it was opened over, and clicks go through it.
- A list that changes under the selection, from typing or scrolling, makes it jump, not glide across content that's been replaced. So do the first frame after opening, and a show while it's already open.
- Typing doesn't cross-fade: the results change in place. Only going to another page does.
- A frame clock that sleeps while nothing moves, and frames that give way to waiting input.
- It follows Windows' animation effects setting, and has its own switch in Settings → General.

**Why.** The owner asked for animations where they don't make Orbit slower to use. A drawn frame costs about 0.9 ms (1.2 ms while the height changes), so motion at the screen's refresh rate is affordable.

**Checked on a real screen** (2026-11-12, 2560x1440 at 300 Hz, recorded frame by frame over a striped window): the first frame shows about 13 ms after the hotkey, with focus, so keys typed straight away all land; focus is back in the window behind within 3 ms of Esc, and a click 20 ms into the fade-out reaches it; selection, menu, page and height all move as above; nothing is drawn while nothing moves. With the switch off, every change is complete on its first frame. While the launcher grows, Windows moves the blur a frame or two after the panel, so for those frames the bottom strip of the panel shows what's behind it unblurred; 1.3.1, which jumped the whole way in one frame, left up to three times as much showing.

**Not done.** The macOS host doesn't move yet.

**Changed (2026-11-28).** The launcher no longer fades in or out, and nothing a key does moves. See the next decision.

## Keys move things at once, and the launcher opens and closes at once

**Decision.** The launcher appears whole on its first frame and goes in one step: no fade, and no rise into place. Inside it, whatever a key changes is there on the next frame: the selection jumps to its row, a menu opened with Ctrl+K is there whole, a page opened with Enter or left with Esc replaces the last without a cross-fade, and the bottom edge goes straight to its new height as you type. Opening counts as using the keys, so a list that arrives just after it opens is there at once too. The pointer brings the motion back: once it moves, clicks or scrolls in the launcher, what it does glides, rises and cross-fades as before, until the next key that isn't a modifier. The typing test's caret still glides from letter to letter, since that's part of the test. In Settings, Enter or Space on an extension opens or closes it at once, and a click still slides it. The Animations switch and Windows' animation effects still turn off what's left.

**Why.** The owner asked for no animation when the launcher opens, and for things done with the keys to have little or none. Someone driving Orbit from the keyboard wants each key's result straight away, and doesn't watch the selection travel.

**Trade-off.** With glass on and "Shrink to fit results", a list that grows as you type can show a sliver of unblurred background at its bottom edge for a frame or two, as 1.3.1 did, because Windows moves the blur a frame after the panel. Easing the height hid most of it.

## The pointer lights a row, and only a click chooses it

**Decision.** The pointer over a row, a menu entry or an emoji lights it with a fainter wash than the selection's (in high contrast, an outline in the selection's colour), and the selection stays where the keys put it. A click selects what's under the pointer and opens it, as it always did, and a right click selects it and opens its actions. The launcher opening under a still pointer lights nothing, and the first row stays selected. The light goes when the pointer leaves or a key other than a modifier is pressed, and comes back when the pointer moves. Scrolling with the wheel counts as moving it.

**Why.** The owner asked for it. With the pointer in the middle of the screen, opening Orbit chose whatever row came up under it, so Enter didn't run the top result.

**Not done.** The macOS host still selects the row under the pointer when it moves.

## Settings is quiet

**Decision.** Settings is drawn flat. A group of settings is rows on the page with a hairline between them and a line under its heading, not a raised card. Buttons are outlined, and a dangerous one only has red words. A drop-down is its value and a chevron until the pointer or the keyboard is on it. A page starts with its name and one line about it, with no badge. The page list has plain symbols and group names (Keyboard, Your things, Manage), no title, and the search box above it. In the dark the page is close to black and the list a step darker; in the light the page is white. Its words are drawn with DirectWrite, as the launcher's are. The forms for snippets and links, and Setup, keep the raised look.

**Why.** The owner found Settings ugly beside the launcher, the feel of it more than the layout, and asked for something like Notion, Linear and Raycast.

## Settings moves at the screen's refresh rate

**Decision.** In Settings a hover, a focus ring and a field's outline fade. A switch's knob, the theme picker's chosen part and the page list's highlight slide. One page fades into the next over 100 ms, and the wheel glides a long page instead of stepping it. All of it is drawn once for each refresh of the screen, from the same kind of frame clock as the launcher's, and what moves is drawn between pixels so that a slow move doesn't step. Keys still act at once: a key held in the page list moves the highlight straight away, and the page is built when the key is let go. A press anywhere outside the search box leaves it. The Animations switch and Windows' animation effects turn the motion off, and then a page still changes in one piece.

**Why.** The owner asked for subtle animations, and then found the first attempt not smooth enough. Measuring found why: timers that tick about 64 times a second on a 300 Hz screen, moves in whole pixels, and a page change that painted piece by piece.

**Measured** (2026-11-30, 2560x1440 at 300 Hz, on a hidden desktop with the display on): frames 3.3 ms apart in fades, glides and held keys, each about 0.7 ms to draw; a page change holds the window for up to 8 ms, twice, under the fade.

**Not decided.** While one page fades into the next, both pages' words show at once for about 30 ms. Fading only the new page in, or swapping at once, are the other ways.

## The wheel glides the launcher's list

**Decision.** Turning the wheel over the launcher scrolls its list at once and the picture glides there over about 60 ms, with the rows leaving the top fading under the search box. The highlight carries on from where it was drawn, so it stays put when the scroll pushes the selection onto the next row. Small turns add up, so a touchpad or a free-spinning wheel scrolls as far as it was turned, and a notch moves as many rows as Windows' own setting for the wheel asks for (three lines is two rows). Keys still scroll at once. A row's title rests a little back from white and comes forward under the pointer and when it's selected, and the words beside it come forward with it. The launcher's frames now come at the screen's refresh rate too.

**Why.** The owner asked for scrolling and for words that brighten under the pointer. Before, every message from the wheel moved two rows whatever its size, with no motion.

**Not done.** The emoji grid and the menus still scroll in steps, and the thin scrollbar can't be dragged. A real wheel hasn't been tried on a real screen yet, only unit tests and off-screen frames.

## Dark greys are pure greys

**Decision.** Every grey the dark theme draws has its red, green and blue the same: the launcher's sheet (#141414) and its menus, the Settings page (#131313) and its list, and their lines, selections, keycaps and grey words. The sheet and the page are also darker than they were.

**Why.** The owner asked for darker backgrounds, then saw the slight blue in the greys and asked for it to go.

**Not done.** The light theme's greys keep their slight cool cast.

## App icons follow app updates

**Decision.** The indexer keeps a stamp for each app icon: a packaged app's install folder, which names its version, or the time and size of the program its shortcut points at. An icon is read again when its stamp changes, and every icon is read once a day for apps that update themselves behind an unchanged program. The launcher runs the indexer every six hours as well as on Start menu changes, and drops the icons it holds when an icon file changed.

**Why.** An icon used to be read only when its file was missing, and an update keeps the app's id, so updated apps kept their old icons until "Rebuild App Index". The owner found 14 of 136 out of date. Reading every icon on every run takes about five times as long (1.7 s against 0.35 s), so stamps decide instead.

## The launcher is quiet, and denser

**Decision.** The search box is 58 px tall with no line under it, rows are 40 px, and nine of them show. The footer's left side shows the ring alone at home and how many results there are while searching, and its keys don't change as you type. The arrow keys stop at the first and last row instead of going round. Turning the wheel moves the list under the selection, never the selection along the list.

**Why.** The owner liked the quiet look but found the rows too tall and wanted more of them, and asked for each of these by name.

## Ctrl+K's menu says what it acts on

**Decision.** The menu is 320 px wide and sits a little above the footer. Its first line names what it acts on and takes typing to narrow it, in place of a search box. Its actions come in groups (use it, keep it, take it away) with a hairline between, the ones that remove things last. Keys are written as quiet words and shown as keycaps only on the chosen row. The list behind dims to 40%, and the row the menu is about to 80%, so the menu is clearly in front.

**Why.** The owner picked this from three mockups: the menu in place of the list, and a side panel, were the others.

## Selected text is a grey block

**Decision.** Selected text in the launcher is a solid block the height of the line with white letters, square at the ends, as in any Windows text box, but in a grey of Orbit's own: #646464 on dark, #6C6C6C on light. High contrast keeps Windows' colours.

**Why.** It used to be the Windows accent at low strength with round corners. The owner's accent is a warm grey, so selected words looked like a label rather than a selection. Windows' own blue read as selected but didn't match the launcher; the owner asked for "grey but in that native feeling".

## Three new command icon styles, beside the old ones

**Decision.** Settings → General → Command icons offers One grey, Amber point and Solid, drawn by Orbit from a second set of drawings that fill the whole 24 px place. Plain, Coloured, Grey tiles and Tinted tiles stay, marked "(legacy)", and Plain is still the default. While a new style is on, the small symbols in menus and the footer use the new drawings too, in one colour. In Amber point about a dozen single-stroke symbols (arrows, plus, tick, play, folder and so on) have no part to pick out and stay grey.

**Why.** The owner couldn't choose between the three and asked for all of them for now. Once one is chosen, the others can go.

## Three small games

**Decision.** Snake, Orbit Run (a maze chase where a big dot lets you chase the squares for six seconds) and Star Drift (a space shooter) open from the search like any command. Their rules live in `orbit-core`, apart from the drawing. Best scores are kept in settings.

**Why.** The owner wanted something fun in the launcher that doesn't get in the way of work: they're found only by name.

## Settings' drop-downs open Orbit's own list

**Decision.** A drop-down in Settings is still a Windows combo box underneath, but its list is Orbit's own: a rounded panel with a shadow and an edge in the theme's grey, 4 px under the value and lined up with its right edge, with padded rows, a soft highlight under the pointer and a check by the current choice. It fades in, and closes on Esc, Tab, a click outside or the window moving. The arrow keys, Enter and typing a letter work as in Windows' own list. Closed, a drop-down shows only its value and a chevron, and only that part lights up or takes clicks. When a screen reader is running, Windows' own list opens instead.

**Why.** Windows' own list was square, had a light system border in the dark theme and sat on top of the field. The owner called it the one bad part of the new Settings, and then didn't want the highlight to cover the blank space before the value.

## A theme change swaps the Settings window in place

**Decision.** Changing the theme still builds a new Settings window, but builds it hidden (cloaked) behind a picture of the old one. Once it has painted, it takes the old one's place, the old one goes, and the picture fades out over 180 ms.

**Why.** Closing the window and opening a new one made it flash about three times.

## What opening draws stays through the idle trim

**Decision.** Fifteen seconds after the launcher hides, Orbit gives its working set back and lets go of the text and symbols it has drawn, except those the home search drew as it opened, before any key or click. Those are let go too when memory is short, or at every trim in low resource mode.

**Why.** Most opens come after a pause, so most opens were the slow kind: everything on the first frame was laid out and rasterized again. Keeping everything halved that frame, but also kept up to 3 MB that typing had left behind, which the next open doesn't use. Figures are in [PERFORMANCE_BUDGET.md](PERFORMANCE_BUDGET.md#opening-after-a-pause).

**Cost.** The first results typed after a pause are drawn afresh, as is a list opened by its own hotkey, or a search kept from last time.

## A brief process of its own puts big pictures on the clipboard

**Decision.** Pasting or copying a stored picture of 2 MB or more starts `orbit --put-picture`, which puts it on the clipboard and ends. If that fails, crashes or takes over a second, Orbit does it itself.

**Why.** Windows leaves the process that puts something on the clipboard holding a copy of it, until something else is copied, and offers no way to let go of it sooner. For a screenshot that was 14 MB. The owner asked that a copied picture not stay in memory.

**Cost.** About 30 to 40 ms more for a big picture, mostly for the process to start. Smaller ones aren't worth that, so they stay in memory until the next copy.

## Cards under the search box

**Decision.** While nothing is typed on the home search, a row of up to four cards can sit between the search box and the list: Weather, Now Playing, Timer and Notes. The row is 12 units wide and always full: a card is 3, 4, 6, 8, 9 or all 12 units, adding or removing one shares the row evenly, and making one wider takes the room from its nearest neighbours. A card shows more as it grows: Weather adds the day's high and low and then the coming hours, Now Playing adds its buttons, Notes adds a second and third note. The row is empty until "Manage Widgets" adds a card, and "Show or Hide Widgets" or Settings → General puts it away without forgetting it. The cards take the room of two results, so the launcher is no taller, and a launcher set too short to leave three results shows none. Up from the first result moves onto the cards, Left and Right between them, Down back; Enter opens the card's own view, Space plays, pauses or starts, and Ctrl+K or a right click lists everything else, including moving, resizing and removing. Typing anything puts them away. The card with the keys takes the same fill a selected result has. With the Spotlight extension on, Enter on the Now Playing card opens Play on Spotlight when nothing is playing, and the card's menu has it always, with Like This Song and Toggle Shuffle when the music is Spotlight's. With music playing, Enter and Space play and pause. The card's buttons act when the mouse button goes down, and play or pause changes its symbol at once, before the app has answered. A key held down on a card is one press: Windows says which key-downs are repeats, and those are left alone.

**Why.** The owner saw Raycast's widgets and asked for them in Orbit. Each card reuses something Orbit already had (the weather view, the timer, notes) or Windows already knows (what's playing), so nothing new is fetched and no account is needed. Clipboard history has no card: it would show what you copied to anyone looking at the screen each time the launcher opens.

**Cost.** With the Weather card on the row, the forecast is asked for when the launcher opens, not only when the weather is opened ([PRIVACY.md](PRIVACY.md#weather)). With Now Playing, a thread listens for what's playing while the launcher is open with the card on it, and asks every two seconds in case Windows didn't say. Extensions can't add cards yet. Windows only.

## Spotlight's controls are commands in the search

**Decision.** Pause or Play, Next Song, Previous Song, Like This Song, Toggle Shuffle, Change Repeat, Volume Up and Volume Down are commands of the Spotlight extension, found from the home search like Orbit's own, each with an alias, a hotkey and a switch. The "Spotlight Now Playing" list and its `np` keyword are gone; `sp` still searches and plays. Run from the launcher, a control leaves it open and says what happened under the search box, so several can follow one another; from a hotkey only a failure is said. Controls are done one at a time, in the order they were asked for, since shuffle, repeat and like read how things stand before changing them. Enter held down on one is one press, except on the two volume commands, where it's a step each time Spotlight has done the last. An alias or hotkey kept from the list that's gone opens Play on Spotlight. In Settings → Extensions, a command under an extension that's on and has more than one command gets a switch of its own, which is the same "hidden" setting the Search page's Shown switch writes. "Pause or Play" is named that way round so "pause" finds it ahead of Pause Clipboard History.

**Why.** The owner didn't like opening a list to pause, searched "pause" on the home search and found only the list's name, and asked for the controls as root commands they can turn on and off one by one.

**Cost.** Up to eight more rows for "spotlight" in the search, until some are turned off. What's playing and what's next are no longer listed anywhere in Orbit but the Now Playing card.

## AI is one chat, and Tab opens it

**Decision.** Asking AI takes the launcher's whole window as one chat: questions sit to the right in the grey a selected result has, answers are plain text on the left, and there's no list of chats and no second pane. Tab on the home search, with nothing typed and no card lit, opens it when the AI extension is on (the footer says so); with something typed, Tab still fills in the faint completion. In the chat, and in the rows that set AI up, Tab with nothing typed or Esc goes back; from the list of models both go back to the chat. A new question goes to the top of the view and its answer is written under it as the provider streams it, so the start of an answer never scrolls away while it's read; Up, Down, Page Up, Page Down and the wheel move through the chat. Enter does nothing while an answer is on its way (Ctrl+K has Stop), and with nothing typed it copies the last answer. The chat is kept until New Chat (Ctrl+N), Forget Key or Orbit quits. A question that failed or was stopped offers Ask Again and isn't sent as context. Answers are plain text: no Markdown is drawn, and text can't be picked with the mouse.

**Why.** The owner didn't like chats listed on the left with answers on the right, where a second question was added to the first in the search box, and asked for Tab on the empty search to go to an AI mode that is a single thread. Streaming is there because a blank window for the length of an answer reads as stuck.

**Cost.** Older answers can only be copied with Copy Whole Chat. One chat at a time, kept in memory only. The window is always its full height in the chat. Windows only.

## Settings sync through a server of your own

**Decision.** Settings → Data → Sync connects this PC to a sync server with its address and a token for this device. One document, `settings`, is shared: favourites, aliases, hidden items, quicklinks, and how Orbit looks and behaves. Every sync gets the document, puts this device's changes in, takes in the rest, and writes it back only on condition that nobody else has written since. When somebody has, the server answers 412 and Orbit starts again from the newest document, up to five times in a row. Settings changed on different devices all survive, and quicklinks, aliases, hidden items and favourites are told apart one by one. When two devices changed the same thing, the later change wins on every device. A change is noted on disk before anything is sent, so one made with no connection waits, also through a restart. On first connecting, what the server has wins and this PC only fills in what it lacks. A document written by a newer Orbit is left alone. Settings that arrive wait until the launcher is closed, so results don't move under the user.

What belongs to one device stays there: shortcuts and HyperKey, the screen, clipboard history's settings (a shorter limit deletes things), custom commands and extensions (they run programs), and the terms that were accepted.

What only means something on one system goes between devices with that system and no others: ids of apps, paths of files, and the apps that keep the shortcut. It's in the document under the system's name, and other systems carry it along. The order of favourites is kept for each system too, as each has favourites the others don't: one order for all would lose the places of whatever the last device to write it lacks. A favourite added on one system goes last on the others. This is the document's version 2. Version 1, in test builds only, had favourites as one list and gave every system the paths and ids of the others. An Orbit that knows only version 1 takes version 2 for a newer Orbit's and leaves it alone, so it can't undo this.

`settings.json` is written before `sync.json` says a change was taken in. The other way round, a write that failed left an old value that read as a new change after a restart, and undid the other device's. What's coming in is noted in `sync.json` first, so that when Orbit stops in between, it isn't taken for a change made here either. When `settings.json` is missing or damaged, what's shared is put back from `sync.json`, with any change still waiting. The defaults would otherwise pass for changes and reset every device.

A server can lose its document, or go back to an older copy from a backup. Each device knows the time of everything it has seen there, so it offers again what's missing or older now, rather than taking the loss for a reset. To empty the document for good, disconnect every device first.

A quicklink's id comes from its name. When two devices each made a "Docs" for a different address before either had seen the other's, the second to sync gives its own a new id, and both stay. A device that's connected again counts as new too: a quicklink whose address was changed elsewhere in the meantime comes back beside the new one, as Orbit can't tell that from two of the same name. So does a link deleted elsewhere in the meantime, and one whose address is changed right after a sync whose answer never came. A link too many is easy to delete, and a lost one can't be brought back.

`sync.json` can be there and not open, as while a backup has it. That's not the same as not being connected. Orbit then tries again, and doesn't connect anew, which would forget what's waiting. If `settings.json` is gone or damaged at the same time, nothing is saved until the next start.

**Why.** The owner asked for settings to follow them between PCs through their own server, starting with one document. Merging setting by setting means the server only has to keep a document and a revision number, and nobody is asked to choose between two versions of a file.

**Cost.** "Later" goes by each PC's clock, so a clock that's wrong can win when both changed the same setting. The document isn't encrypted for the server, which can read it. The server keeps its copy after Orbit's data is deleted here. Windows only.

## Low Resource Mode keeps copied pictures

**Decision.** Whether copied pictures go into clipboard history depends on "Include images" and on history being kept on disk, and on nothing else. Low Resource Mode and tight memory used to stop them too.

**Why.** The mode was turned on from the launcher, and screenshots then went missing from history for days with "Include images" still on and nothing to say why. Tight memory did the same, until the launcher was next used. A picture is only in memory while it's read and saved, so leaving it out saved little, and a copy that wasn't kept can't be brought back.

**Cost.** Reading a big picture takes its size in memory for a moment, in Low Resource Mode too.

## Windows' own files come from Windows' folder

**Decision.** Every system DLL and system program Orbit uses is taken from Windows' own folder. See `system.rs` and `build.rs`. Common Controls comes from Windows' side-by-side store, as the manifest asks.

**Why.** Orbit then runs the same wherever it's started from.

**Cost.** Opening a file can bring another program's add-on into Orbit. It still finds the DLLs it's linked to in its own folder, but one that looks for others through `PATH` no longer would.
