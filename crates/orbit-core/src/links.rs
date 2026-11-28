//! Checking a quicklink or command before it's saved, with messages a person can act on.

use crate::action::{UrlCheck, as_openable_url, check_url};
use crate::settings::{CustomCommand, QuickLink};

fn slug(prefix: &str, name: &str) -> String {
    let mut out = String::from(prefix);
    for c in name.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

/// An id no other item has, so pins, aliases and usage stay with the right one.
pub fn fresh_id(prefix: &str, name: &str, taken: impl Fn(&str) -> bool) -> String {
    let base = slug(prefix, name);
    if !taken(&base) {
        return base;
    }
    (2..).map(|n| format!("{base}-{n}")).find(|id| !taken(id)).unwrap_or(base)
}

/// Which box a problem is in, so the form can put the cursor there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Name,
    Target,
    Alias,
    /// The change made to a blank, by the blank's place in [`link_params`].
    Change(usize),
}

pub type Problem = (Field, String);

fn check_alias(alias: &str, own_id: &str, links: &[QuickLink], commands: &[CustomCommand]) -> Result<(), Problem> {
    if alias.chars().any(char::is_whitespace) {
        return Err((Field::Alias, "An alias is one word, with no spaces.".to_string()));
    }
    if alias.is_empty() {
        return Ok(());
    }
    let same = |other: &str| other.eq_ignore_ascii_case(alias);
    let other = links
        .iter()
        .find(|link| link.id != own_id && same(&link.alias))
        .map(|link| link.name.as_str())
        .or_else(|| commands.iter().find(|command| command.id != own_id && same(&command.alias)).map(|command| command.name.as_str()));
    match other {
        Some(name) => Err((Field::Alias, format!("“{name}” already uses that alias."))),
        None => Ok(()),
    }
}

/// One blank in a quicklink's address: `{query}`, `{city}`, or `{city=London}` with a default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkParam {
    /// As written between the braces, before any `=` or `|`.
    pub name: String,
    /// What its box says: `Search` for `{query}`, and otherwise its name.
    pub label: String,
    /// Used when it's left empty. `None` means it has to be filled in.
    pub default: Option<String>,
    /// What's done to the value before it goes in, in order, as its first appearance has them.
    /// Changes Orbit doesn't know aren't here; [`check_link`] won't save a link with one.
    pub changes: Vec<Change>,
}

impl LinkParam {
    pub fn required(&self) -> bool {
        self.default.is_none()
    }
}

/// What a change needs written after its `:`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Takes {
    Nothing,
    /// A whole number, such as how many characters.
    Count,
    /// Some text to look for.
    Text,
}

/// A change made to what's typed into a blank before it goes in the address, written after a `|`:
/// `{order|drop-first:2}` turns 6010712 into 10712. A blank can have several, done in order, and
/// its default is changed too, so it's written the way it would be typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    DropFirst,
    DropLast,
    KeepFirst,
    KeepLast,
    DropStart,
    DropEnd,
    Remove,
    Before,
    After,
    Digits,
    NoSpaces,
    Dashes,
    Underscores,
    Lower,
    Upper,
    NoZeros,
    Pad,
    Raw,
}

impl ChangeKind {
    /// In the order they're offered.
    pub const ALL: [ChangeKind; 18] = [
        ChangeKind::DropFirst,
        ChangeKind::DropLast,
        ChangeKind::KeepFirst,
        ChangeKind::KeepLast,
        ChangeKind::DropStart,
        ChangeKind::DropEnd,
        ChangeKind::Remove,
        ChangeKind::Before,
        ChangeKind::After,
        ChangeKind::Digits,
        ChangeKind::NoSpaces,
        ChangeKind::Dashes,
        ChangeKind::Underscores,
        ChangeKind::Lower,
        ChangeKind::Upper,
        ChangeKind::NoZeros,
        ChangeKind::Pad,
        ChangeKind::Raw,
    ];

    /// How it's written in a link.
    pub fn key(self) -> &'static str {
        match self {
            ChangeKind::DropFirst => "drop-first",
            ChangeKind::DropLast => "drop-last",
            ChangeKind::KeepFirst => "keep-first",
            ChangeKind::KeepLast => "keep-last",
            ChangeKind::DropStart => "drop-start",
            ChangeKind::DropEnd => "drop-end",
            ChangeKind::Remove => "remove",
            ChangeKind::Before => "before",
            ChangeKind::After => "after",
            ChangeKind::Digits => "digits",
            ChangeKind::NoSpaces => "no-spaces",
            ChangeKind::Dashes => "dashes",
            ChangeKind::Underscores => "underscores",
            ChangeKind::Lower => "lower",
            ChangeKind::Upper => "upper",
            ChangeKind::NoZeros => "no-zeros",
            ChangeKind::Pad => "pad",
            ChangeKind::Raw => "raw",
        }
    }

    /// Its name in the list it's picked from.
    pub fn label(self) -> &'static str {
        match self {
            ChangeKind::DropFirst => "Drop the first characters",
            ChangeKind::DropLast => "Drop the last characters",
            ChangeKind::KeepFirst => "Keep the first characters",
            ChangeKind::KeepLast => "Keep the last characters",
            ChangeKind::DropStart => "Take off a start",
            ChangeKind::DropEnd => "Take off an ending",
            ChangeKind::Remove => "Remove text",
            ChangeKind::Before => "Keep what's before",
            ChangeKind::After => "Keep what's after",
            ChangeKind::Digits => "Keep only the digits",
            ChangeKind::NoSpaces => "Remove the spaces",
            ChangeKind::Dashes => "Spaces to dashes",
            ChangeKind::Underscores => "Spaces to underscores",
            ChangeKind::Lower => "Lowercase",
            ChangeKind::Upper => "Uppercase",
            ChangeKind::NoZeros => "Drop leading zeros",
            ChangeKind::Pad => "Pad with zeros",
            ChangeKind::Raw => "Leave symbols as they are",
        }
    }

    /// What it does to something typed, shown beside its name in the list.
    pub fn example(self) -> &'static str {
        match self {
            ChangeKind::DropFirst => "6010712 → 10712",
            ChangeKind::DropLast => "10712-B → 10712",
            ChangeKind::KeepFirst => "2026-11-28 → 2026",
            ChangeKind::KeepLast => "AB-12345 → 12345",
            ChangeKind::DropStart => "ORD-10712 → 10712",
            ChangeKind::DropEnd => "report.pdf → report",
            ChangeKind::Remove => "12-34-56 → 123456",
            ChangeKind::Before => "ada@mail.com → ada",
            ChangeKind::After => "x.com/u/ada → ada",
            ChangeKind::Digits => "(020) 7946 → 0207946",
            ChangeKind::NoSpaces => "AB12 3CD → AB123CD",
            ChangeKind::Dashes => "new york → new-york",
            ChangeKind::Underscores => "new york → new_york",
            ChangeKind::Lower => "ABC-12 → abc-12",
            ChangeKind::Upper => "abc-12 → ABC-12",
            ChangeKind::NoZeros => "000451 → 451",
            ChangeKind::Pad => "451 → 000451",
            ChangeKind::Raw => "a/b stays a/b, not a%2Fb",
        }
    }

    pub fn takes(self) -> Takes {
        match self {
            ChangeKind::DropFirst | ChangeKind::DropLast | ChangeKind::KeepFirst | ChangeKind::KeepLast | ChangeKind::Pad => Takes::Count,
            ChangeKind::DropStart | ChangeKind::DropEnd | ChangeKind::Remove | ChangeKind::Before | ChangeKind::After => Takes::Text,
            _ => Takes::Nothing,
        }
    }

    /// What the box for its number or text says while it's empty.
    pub fn hint(self) -> &'static str {
        match self {
            ChangeKind::Pad => "Digits",
            ChangeKind::DropStart => "Such as 60",
            ChangeKind::DropEnd => "Such as .pdf",
            ChangeKind::Remove => "Such as -",
            ChangeKind::Before => "Such as @",
            ChangeKind::After => "Such as /",
            _ => "How many",
        }
    }

    fn from_key(key: &str) -> Option<ChangeKind> {
        // Raycast's names for two of them, so imported links keep working.
        let key = match key {
            k if k.eq_ignore_ascii_case("uppercase") => "upper",
            k if k.eq_ignore_ascii_case("lowercase") => "lower",
            k => k,
        };
        ChangeKind::ALL.into_iter().find(|kind| kind.key().eq_ignore_ascii_case(key))
    }
}

/// The biggest number a change takes, which is plenty for characters or digits.
const CHANGE_COUNT_MAX: usize = 999;

/// One change to a blank's value, such as `drop-first:2`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub kind: ChangeKind,
    /// What follows its `:`, as written. Empty for a change that takes nothing.
    pub value: String,
}

impl Change {
    pub fn new(kind: ChangeKind, value: &str) -> Change {
        let value = if kind.takes() == Takes::Nothing { String::new() } else { value.to_string() };
        Change { kind, value }
    }

    /// Reads one change, or gives back what it says when it isn't one Orbit knows.
    fn parse(step: &str) -> Result<Change, String> {
        let (key, value) = step.split_once(':').unwrap_or((step, ""));
        let kind = ChangeKind::from_key(key.trim()).ok_or_else(|| key.trim().to_string())?;
        // Spaces around the text don't count, unless they're all there is: before: keeps the first word.
        let value = if value.trim().is_empty() { value } else { value.trim() };
        Ok(Change::new(kind, value))
    }

    /// As it's written in a link. `|`, `{` and `}` can't be in it, since they'd end it.
    pub fn written(&self) -> String {
        let value: String = self.value.chars().filter(|c| !matches!(c, '|' | '{' | '}')).collect();
        if self.kind.takes() == Takes::Nothing || value.is_empty() { self.kind.key().to_string() } else { format!("{}:{value}", self.kind.key()) }
    }

    fn count(&self) -> Option<usize> {
        self.value.trim().parse::<usize>().ok().filter(|count| *count <= CHANGE_COUNT_MAX)
    }

    /// Why it can't be used as it's written, if it can't.
    pub fn problem(&self) -> Option<String> {
        match self.kind.takes() {
            Takes::Nothing => None,
            Takes::Count if self.value.trim().is_empty() => {
                Some(if self.kind == ChangeKind::Pad { "Say how many digits to pad to, such as 6." } else { "Say how many characters, such as 2." }.to_string())
            }
            Takes::Count if self.count().is_none() => Some(format!("“{}” isn't a number Orbit can use. Try one such as 2.", self.value.trim())),
            Takes::Count => None,
            Takes::Text if self.value.is_empty() => Some("Type the text to look for.".to_string()),
            Takes::Text => None,
        }
    }

    /// What it does to `value`. Letters it looks for match whatever their case.
    pub fn apply(&self, value: &str) -> String {
        let n = self.count().unwrap_or(0);
        let length = value.chars().count();
        let text = self.value.as_str();
        match self.kind {
            ChangeKind::DropFirst => value.chars().skip(n).collect(),
            ChangeKind::DropLast => value.chars().take(length.saturating_sub(n)).collect(),
            ChangeKind::KeepFirst => value.chars().take(n).collect(),
            ChangeKind::KeepLast => value.chars().skip(length.saturating_sub(n)).collect(),
            ChangeKind::DropStart => match value.get(..text.len()) {
                Some(start) if !text.is_empty() && start.eq_ignore_ascii_case(text) => value[text.len()..].to_string(),
                _ => value.to_string(),
            },
            ChangeKind::DropEnd => match value.len().checked_sub(text.len()).and_then(|at| value.get(at..).map(|end| (at, end))) {
                Some((at, end)) if !text.is_empty() && end.eq_ignore_ascii_case(text) => value[..at].to_string(),
                _ => value.to_string(),
            },
            ChangeKind::Remove => {
                let mut out = value.to_string();
                while let Some(at) = find_text(&out, text) {
                    out.replace_range(at..at + text.len(), "");
                }
                out
            }
            ChangeKind::Before => find_text(value, text).map_or(value, |at| &value[..at]).to_string(),
            ChangeKind::After => rfind_text(value, text).map_or(value, |at| &value[at + text.len()..]).to_string(),
            ChangeKind::Digits => value.chars().filter(char::is_ascii_digit).collect(),
            ChangeKind::NoSpaces => value.chars().filter(|c| !c.is_whitespace()).collect(),
            ChangeKind::Dashes => value.split_whitespace().collect::<Vec<_>>().join("-"),
            ChangeKind::Underscores => value.split_whitespace().collect::<Vec<_>>().join("_"),
            ChangeKind::Lower => value.to_lowercase(),
            ChangeKind::Upper => value.to_uppercase(),
            ChangeKind::NoZeros => {
                let rest = value.trim_start_matches('0');
                if rest.is_empty() && !value.is_empty() { "0".to_string() } else { rest.to_string() }
            }
            ChangeKind::Pad => format!("{}{value}", "0".repeat(n.saturating_sub(length))),
            ChangeKind::Raw => value.to_string(),
        }
    }

    /// What it does, in words that follow "it": "drops the first 2 characters".
    pub fn describe(&self) -> String {
        let n = self.count().unwrap_or(0);
        let characters = if n == 1 { "character".to_string() } else { format!("{n} characters") };
        let first = if n == 1 { "first character".to_string() } else { format!("first {characters}") };
        let last = if n == 1 { "last character".to_string() } else { format!("last {characters}") };
        let text = &self.value;
        match self.kind {
            ChangeKind::DropFirst => format!("drops the {first}"),
            ChangeKind::DropLast => format!("drops the {last}"),
            ChangeKind::KeepFirst => format!("keeps the {first}"),
            ChangeKind::KeepLast => format!("keeps the {last}"),
            ChangeKind::DropStart => format!("takes {text} off the start"),
            ChangeKind::DropEnd => format!("takes {text} off the end"),
            ChangeKind::Remove => format!("removes every {text}"),
            ChangeKind::Before => format!("keeps what's before the first {text}"),
            ChangeKind::After => format!("keeps what's after the last {text}"),
            ChangeKind::Digits => "keeps only the digits".to_string(),
            ChangeKind::NoSpaces => "removes the spaces".to_string(),
            ChangeKind::Dashes => "turns spaces into dashes".to_string(),
            ChangeKind::Underscores => "turns spaces into underscores".to_string(),
            ChangeKind::Lower => "makes it lowercase".to_string(),
            ChangeKind::Upper => "makes it uppercase".to_string(),
            ChangeKind::NoZeros => "drops leading zeros".to_string(),
            ChangeKind::Pad => format!("pads it with zeros to {n} digits"),
            ChangeKind::Raw => "leaves its symbols as they are".to_string(),
        }
    }
}

/// Where `text` first is in `value`, whatever the case of its letters.
fn find_text(value: &str, text: &str) -> Option<usize> {
    // Changing only ASCII letters' case keeps every byte where it was.
    (!text.is_empty()).then(|| value.to_ascii_lowercase().find(&text.to_ascii_lowercase())).flatten()
}

fn rfind_text(value: &str, text: &str) -> Option<usize> {
    (!text.is_empty()).then(|| value.to_ascii_lowercase().rfind(&text.to_ascii_lowercase())).flatten()
}

/// The changes after a blank's name, `drop-first:2|upper`, in order. One Orbit doesn't know comes
/// back as an error naming it.
fn parse_changes(text: &str) -> Vec<Result<Change, String>> {
    text.split('|').filter(|step| !step.trim().is_empty()).map(Change::parse).collect()
}

/// Puts `value` through `changes`, skipping any that can't be used as written.
pub fn apply_changes(changes: &[Change], value: &str) -> String {
    let changed = changes.iter().filter(|change| change.problem().is_none()).fold(value.to_string(), |value, change| change.apply(&value));
    changed.trim().to_string()
}

/// The longest name a blank can have. Anything longer in braces is part of the address.
const PARAM_NAME_MAX: usize = 40;

/// A blank, where it is in the address.
struct Spot<'a> {
    range: std::ops::Range<usize>,
    name: &'a str,
    /// As written after the `=`.
    default: Option<&'a str>,
    /// As written after the first `|`.
    changes: &'a str,
}

impl Spot<'_> {
    fn known_changes(&self) -> Vec<Change> {
        parse_changes(self.changes).into_iter().filter_map(Result::ok).collect()
    }
}

/// Every `{…}` in `url` that names a blank, in order: `{name}`, `{name=default}`, and either with
/// changes after a `|`. Braces around anything else, such as `{}` or JSON, stay part of the address.
fn placeholders(url: &str) -> Vec<Spot<'_>> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(open) = url[from..].find('{').map(|at| at + from) {
        let Some(close) = url[open + 1..].find(['{', '}']).map(|at| at + open + 1) else { break };
        if url.as_bytes()[close] == b'{' {
            from = close;
            continue;
        }
        let inner = &url[open + 1..close];
        let (head, changes) = inner.split_once('|').unwrap_or((inner, ""));
        let (name, default) = match head.split_once('=') {
            Some((name, default)) => (name.trim(), Some(default)),
            None => (head.trim(), None),
        };
        let fits = !name.is_empty()
            && name.chars().count() <= PARAM_NAME_MAX
            && name.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.'));
        if fits {
            out.push(Spot { range: open..close + 1, name, default, changes });
        }
        from = close + 1;
    }
    out
}

/// The blanks in a link's address, each once, in the order they first appear.
pub fn link_params(url: &str) -> Vec<LinkParam> {
    let mut out: Vec<LinkParam> = Vec::new();
    for spot in placeholders(url) {
        if out.iter().any(|param| param.name.eq_ignore_ascii_case(spot.name)) {
            continue;
        }
        let label = if spot.name.eq_ignore_ascii_case("query") { "Search".to_string() } else { spot.name.to_string() };
        out.push(LinkParam { name: spot.name.to_string(), label, default: spot.default.map(str::to_string), changes: spot.known_changes() });
    }
    out
}

/// The address with blank `name`'s changes, everywhere it appears, made `changes`. Its name and
/// default stay as they were written.
pub fn with_changes(url: &str, name: &str, changes: &[Change]) -> String {
    let mut out = String::with_capacity(url.len() + 16);
    let mut last = 0;
    for spot in placeholders(url).into_iter().filter(|spot| spot.name.eq_ignore_ascii_case(name)) {
        out.push_str(&url[last..spot.range.start]);
        out.push('{');
        out.push_str(spot.name);
        if let Some(default) = spot.default {
            out.push('=');
            out.push_str(default);
        }
        for change in changes {
            out.push('|');
            out.push_str(&change.written());
        }
        out.push('}');
        last = spot.range.end;
    }
    out.push_str(&url[last..]);
    out
}

/// The first change in the address that can't be used, by its blank's place in [`link_params`],
/// and why.
pub fn change_problem(url: &str) -> Option<(usize, String)> {
    let params = link_params(url);
    placeholders(url).into_iter().find_map(|spot| {
        let at = params.iter().position(|param| param.name.eq_ignore_ascii_case(spot.name)).unwrap_or(0);
        parse_changes(spot.changes).into_iter().find_map(|change| match change {
            Err(key) => Some((at, format!("“{key}” in {{{}}} isn't a change Orbit knows.", spot.name))),
            Ok(change) => change.problem().map(|problem| (at, problem)),
        })
    })
}

/// The first blank that has to be filled in and isn't, by its place in [`link_params`].
pub fn missing_param(url: &str, values: &[String]) -> Option<usize> {
    link_params(url)
        .iter()
        .enumerate()
        .find(|(at, param)| param.required() && values.get(*at).is_none_or(|value| value.trim().is_empty()))
        .map(|(at, _)| at)
}

/// What goes in one blank: what was typed for it, or its default, put through its changes.
fn spot_value(spot: &Spot, params: &[LinkParam], values: &[String]) -> (String, Vec<Change>) {
    let index = params.iter().position(|param| param.name.eq_ignore_ascii_case(spot.name));
    let typed = index.and_then(|at| values.get(at)).map(|value| value.trim()).filter(|value| !value.is_empty());
    let changes = spot.known_changes();
    (apply_changes(&changes, typed.or(spot.default).unwrap_or("")), changes)
}

/// The address with every blank filled in: `values` in the order of [`link_params`], or a blank's
/// default where its value is empty, each put through the blank's changes. Each value is
/// percent-encoded, so it can't change the shape of the address, unless it's to be left as it is.
/// A space is `+` in the part after `?`, and `%20` before it.
/// In a file or folder's path, blanks are filled with what was typed, as it is.
pub fn fill_link(url: &str, values: &[String]) -> String {
    if is_path(url) {
        return fill_path(url, values);
    }
    let params = link_params(url);
    let spots = placeholders(url);
    let in_blank = |at: usize| spots.iter().any(|spot| spot.range.contains(&at));
    let query_start = url.char_indices().find(|&(at, c)| c == '?' && !in_blank(at)).map(|(at, _)| at);
    let fragment_start = url.char_indices().find(|&(at, c)| c == '#' && !in_blank(at)).map_or(usize::MAX, |(at, _)| at);
    let mut out = String::with_capacity(url.len() + 16);
    let mut last = 0;
    for spot in &spots {
        out.push_str(&url[last..spot.range.start]);
        let (value, changes) = spot_value(spot, &params, values);
        if changes.iter().any(|change| change.kind == ChangeKind::Raw) {
            // Still never a space, a quote or a control character, which would end the address.
            out.push_str(&encode_only_unsafe(&value));
        } else {
            let plus = query_start.is_some_and(|start| spot.range.start > start) && spot.range.start < fragment_start;
            out.push_str(&encode(&value, plus));
        }
        last = spot.range.end;
    }
    out.push_str(&url[last..]);
    out
}

/// Whether a link's target is a path on this computer or a network share, not a web address.
pub fn is_path(target: &str) -> bool {
    let target = target.trim().trim_matches('"');
    let bytes = target.as_bytes();
    let drive = bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'\\' | b'/');
    drive || (target.starts_with("\\\\") && target.len() > 2)
}

fn fill_path(path: &str, values: &[String]) -> String {
    let params = link_params(path);
    let mut out = String::with_capacity(path.len() + 16);
    let mut last = 0;
    for spot in placeholders(path) {
        out.push_str(&path[last..spot.range.start]);
        out.push_str(&spot_value(&spot, &params, values).0);
        last = spot.range.end;
    }
    out.push_str(&path[last..]);
    out
}

fn encode(value: &str, space_as_plus: bool) -> String {
    let mut out = String::with_capacity(value.len() + 8);
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            b' ' if space_as_plus => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// A value left as it is, as far as an address can hold it: `/`, `?` and the like stay, and only
/// what would break the address, such as a space or a quote, is encoded.
fn encode_only_unsafe(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 8);
    for byte in value.bytes() {
        match byte {
            b'!'..=b'~' if !matches!(byte, b'"' | b'<' | b'>' | b'\\' | b'^' | b'`' | b'{' | b'|' | b'}') => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// The address with a stand-in in every blank, for checking its shape.
pub fn link_probe(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    let mut last = 0;
    for spot in placeholders(url) {
        out.push_str(&url[last..spot.range.start]);
        out.push('x');
        last = spot.range.end;
    }
    out.push_str(&url[last..]);
    out
}

/// What was typed after a link's alias, as one value per blank: a word each, with the last one
/// taking the rest, so `w london next week` fills a place and then a time.
pub fn split_args(rest: &str, count: usize) -> Vec<String> {
    let rest = rest.trim();
    if count <= 1 {
        return vec![rest.to_string()];
    }
    let mut out = Vec::with_capacity(count);
    let mut remaining = rest;
    while out.len() + 1 < count {
        let Some((word, after)) = remaining.split_once(char::is_whitespace) else { break };
        out.push(word.to_string());
        remaining = after.trim_start();
    }
    if !remaining.is_empty() {
        out.push(remaining.to_string());
    }
    out
}

/// What a link's address should be, with `https://` added to a bare one such as `github.com`.
fn normal_address(typed: &str) -> Result<String, Problem> {
    // A path may hold spaces, and may be pasted in quotes, as Explorer's "Copy as path" gives it.
    if is_path(typed) {
        let path = typed.trim().trim_matches('"').to_string();
        if path.chars().any(char::is_control) {
            return Err((Field::Target, format!("“{typed}” isn't a path Orbit can open.")));
        }
        return Ok(path);
    }
    let probe = link_probe(typed);
    let refused = || (Field::Target, format!("“{typed}” isn't an address Orbit can open."));
    let bare = |probe: &str| as_openable_url(probe).map(|_| format!("https://{typed}"));
    match check_url(&probe) {
        UrlCheck::Blocked(scheme) => Err((Field::Target, format!("Orbit won't open {scheme}: links, because they can run code."))),
        UrlCheck::Invalid => bare(&probe).ok_or_else(refused),
        // example.com:8080 looks like a scheme called "example.com" until the dot gives it away.
        UrlCheck::Unusual(scheme) if scheme.contains('.') || scheme == "localhost" => {
            if typed.contains(char::is_whitespace) { Err(refused()) } else { Ok(format!("https://{typed}")) }
        }
        UrlCheck::Safe | UrlCheck::Unusual(_) => {
            if probe.contains(char::is_whitespace) { Err(refused()) } else { Ok(typed.to_string()) }
        }
    }
}

/// Cleans up what was typed into a quicklink, or says what's wrong with it.
pub fn check_link(link: QuickLink, links: &[QuickLink], commands: &[CustomCommand]) -> Result<QuickLink, Problem> {
    let name = link.name.trim().to_string();
    let alias = link.alias.trim().to_string();
    let typed = link.url.trim();
    if name.is_empty() {
        return Err((Field::Name, "Give it a name.".to_string()));
    }
    if typed.is_empty() {
        return Err((Field::Target, "Add the address it opens.".to_string()));
    }
    let url = normal_address(typed)?;
    if let Some((at, message)) = change_problem(&url) {
        return Err((Field::Change(at), message));
    }
    check_alias(&alias, &link.id, links, commands)?;
    let id = if link.id.is_empty() { fresh_id("link-", &name, |id| links.iter().any(|other| other.id == id)) } else { link.id };
    Ok(QuickLink { id, name, url, alias, open_with: link.open_with.trim().to_string() })
}

/// The same for a command. It runs only when chosen, with no shell in between.
pub fn check_command(command: CustomCommand, links: &[QuickLink], commands: &[CustomCommand]) -> Result<CustomCommand, Problem> {
    let name = command.name.trim().to_string();
    let program = command.program.trim().trim_matches('"').to_string();
    let alias = command.alias.trim().to_string();
    if name.is_empty() {
        return Err((Field::Name, "Give it a name.".to_string()));
    }
    if program.is_empty() {
        return Err((Field::Target, "Choose the program it runs.".to_string()));
    }
    check_alias(&alias, &command.id, links, commands)?;
    let id = if command.id.is_empty() { fresh_id("cmd-", &name, |id| commands.iter().any(|other| other.id == id)) } else { command.id.clone() };
    Ok(CustomCommand {
        id,
        name,
        program,
        alias,
        arguments: command.arguments.trim().to_string(),
        working_dir: command.working_dir.trim().to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(name: &str, alias: &str, url: &str) -> QuickLink {
        QuickLink { id: String::new(), name: name.into(), alias: alias.into(), url: url.into(), open_with: String::new() }
    }

    #[test]
    fn a_bare_address_gets_https() {
        let saved = check_link(link(" GitHub ", "gh", "github.com/a"), &[], &[]).unwrap();
        assert_eq!(saved.url, "https://github.com/a");
        assert_eq!(saved.name, "GitHub");
        assert_eq!(saved.id, "link-github");
        assert_eq!(check_link(link("A", "a", "example.com/{query}"), &[], &[]).unwrap().url, "https://example.com/{query}");
        assert_eq!(check_link(link("A", "", "example.com:8080/x"), &[], &[]).unwrap().url, "https://example.com:8080/x");
    }

    #[test]
    fn files_and_folders_can_be_linked() {
        assert_eq!(check_link(link("Projects", "", "C:\\Users\\me\\My Projects"), &[], &[]).unwrap().url, "C:\\Users\\me\\My Projects", "spaces are fine in a path");
        assert_eq!(check_link(link("Share", "", "\"\\\\nas\\photos\\2026\""), &[], &[]).unwrap().url, "\\\\nas\\photos\\2026", "quotes from Copy as path go");
        assert!(is_path("D:/notes/todo.md") && !is_path("https://x.com") && !is_path("spotify:track:1") && !is_path("\\\\"));
        assert_eq!(fill_link("C:\\Notes\\{day}.md", &["2026 11 07".to_string()]), "C:\\Notes\\2026 11 07.md", "typed as it is, not encoded");
        let mut with_app = link("Doc", "", "C:\\a.txt");
        with_app.open_with = " app-id ".into();
        assert_eq!(check_link(with_app, &[], &[]).unwrap().open_with, "app-id");
    }

    #[test]
    fn other_kinds_of_link_stay_as_typed() {
        assert_eq!(check_link(link("Mail", "", "mailto:a@b.c"), &[], &[]).unwrap().url, "mailto:a@b.c");
        assert_eq!(check_link(link("Song", "", "spotify:track:1"), &[], &[]).unwrap().url, "spotify:track:1");
    }

    #[test]
    fn problems_name_the_box_to_fix() {
        assert_eq!(check_link(link("", "", "x.com"), &[], &[]).unwrap_err().0, Field::Name);
        assert_eq!(check_link(link("A", "", ""), &[], &[]).unwrap_err().0, Field::Target);
        assert_eq!(check_link(link("A", "", "not a link"), &[], &[]).unwrap_err().0, Field::Target);
        assert_eq!(check_link(link("A", "", "javascript:alert(1)"), &[], &[]).unwrap_err().0, Field::Target);
        assert_eq!(check_link(link("A", "two words", "x.com"), &[], &[]).unwrap_err().0, Field::Alias);
        assert!(check_link(link("A", "", "x.com/s?q={query}"), &[], &[]).is_ok(), "choosing it asks for the search");
        assert_eq!(check_link(link("A", "", "x.com/{a b c}/{query} now"), &[], &[]).unwrap_err().0, Field::Target, "only blanks may hold spaces");
    }

    #[test]
    fn blanks_are_found_once_each_in_order() {
        let params = link_params("https://x.example/{city=London}/{query}?d={days}&again={CITY}");
        let names: Vec<_> = params.iter().map(|param| (param.name.as_str(), param.label.as_str(), param.default.as_deref())).collect();
        assert_eq!(names, [("city", "city", Some("London")), ("query", "Search", None), ("days", "days", None)]);
        assert!(!params[0].required() && params[1].required());
        assert!(link_params("https://x.example/{}/{\"a\":1}/{{x}}").iter().all(|param| param.name == "x"), "only names count");
        assert!(link_params("https://plain.example").is_empty());
    }

    #[test]
    fn filling_encodes_each_value_for_where_it_goes() {
        let url = "https://x.example/{place}/s?q={query}#{query}";
        let filled = fill_link(url, &["New York".into(), "a&b c".into()]);
        assert_eq!(filled, "https://x.example/New%20York/s?q=a%26b+c#a%26b%20c");
        assert_eq!(fill_link("https://s?q={query}", &["rust async".into()]), "https://s?q=rust+async", "as searches always were");
        assert_eq!(fill_link("https://x.example/{city=London}", &[String::new()]), "https://x.example/London");
        assert_eq!(fill_link("https://x.example/{a}/{A}", &["é".into()]), "https://x.example/%C3%A9/%C3%A9", "the same blank twice");
    }

    #[test]
    fn a_blank_can_change_what_was_typed() {
        let fill = |url: &str, value: &str| fill_link(url, &[value.to_string()]);
        assert_eq!(fill("https://orders.example/{order|drop-first:2}", "6010712"), "https://orders.example/10712");
        assert_eq!(fill("https://orders.example/{order|drop-start:60}", "6010712"), "https://orders.example/10712");
        assert_eq!(fill("https://orders.example/{order|drop-start:60}", "7010712"), "https://orders.example/7010712", "only when it's there");
        assert_eq!(fill("https://x.example/{a|drop-last:2}", "10712-B"), "https://x.example/10712");
        assert_eq!(fill("https://x.example/{a|keep-first:4}", "2026-11-28"), "https://x.example/2026");
        assert_eq!(fill("https://x.example/{a|keep-last:6}", "01632 960123"), "https://x.example/960123");
        assert_eq!(fill("https://x.example/{a|drop-start:ord-}", "ORD-10712"), "https://x.example/10712", "whatever the case");
        assert_eq!(fill("https://x.example/{a|drop-end:.PDF}", "report.pdf"), "https://x.example/report");
        assert_eq!(fill("https://x.example/{a|remove:-}", "12-34-56"), "https://x.example/123456");
        assert_eq!(fill("https://x.example/{a|before:@}", "ada@mail.com"), "https://x.example/ada");
        assert_eq!(fill("https://x.example/{a|after:/}", "site.com/u/ada"), "https://x.example/ada");
        assert_eq!(fill("https://x.example/{a|before: }", "first second"), "https://x.example/first", "a space on its own counts");
        assert_eq!(fill("https://x.example/{a|digits}", "(020) 7946-0018"), "https://x.example/02079460018");
        assert_eq!(fill("https://x.example/{a|no-spaces}", "AB12 3CD"), "https://x.example/AB123CD");
        assert_eq!(fill("https://x.example/{a|dashes}", "new  york"), "https://x.example/new-york");
        assert_eq!(fill("https://x.example/{a|underscores}", "Ada Lovelace"), "https://x.example/Ada_Lovelace");
        assert_eq!(fill("https://x.example/{a|upper}", "abc-123"), "https://x.example/ABC-123");
        assert_eq!(fill("https://x.example/{a|lowercase}", "ABC"), "https://x.example/abc", "Raycast's name works too");
        assert_eq!(fill("https://x.example/{a|no-zeros}", "000451"), "https://x.example/451");
        assert_eq!(fill("https://x.example/{a|no-zeros}", "000"), "https://x.example/0");
        assert_eq!(fill("https://x.example/{a|pad:6}", "451"), "https://x.example/000451");
        assert_eq!(fill("https://github.com/{repo|raw}", "owner/repo"), "https://github.com/owner/repo");
        assert_eq!(fill("https://github.com/{repo}", "owner/repo"), "https://github.com/owner%2Frepo");
        assert_eq!(fill("https://x.example/{a|raw}", "a b\"c"), "https://x.example/a%20b%22c", "still never a space or a quote");
        assert_eq!(fill("https://x.example/{a | digits | drop-first:2}", "60-10712"), "https://x.example/10712", "in order");
        assert_eq!(fill("https://x.example/{a|drop-first:9}", "é1"), "https://x.example/", "counts characters, not bytes");
        assert_eq!(fill("https://x.example/{days=3|pad:2}", ""), "https://x.example/03", "the default too");
        assert_eq!(fill("C:\\Orders\\{order|drop-first:2}.pdf", "6010712"), "C:\\Orders\\10712.pdf");
        assert_eq!(fill("https://x.example/{a}/{A|upper}", "b"), "https://x.example/b/B", "each place has its own");
    }

    #[test]
    fn changes_are_read_written_and_checked() {
        let params = link_params("https://x.example/{order=6010712|drop-first:2|upper}");
        assert_eq!(params[0].name, "order");
        assert_eq!(params[0].default.as_deref(), Some("6010712"));
        assert_eq!(params[0].changes, [Change::new(ChangeKind::DropFirst, "2"), Change::new(ChangeKind::Upper, "")]);
        assert_eq!(params[0].changes[0].describe(), "drops the first 2 characters");
        let url = "https://x.example/{Order=1}/{order|digits}?q={query}";
        assert_eq!(with_changes(url, "order", &[Change::new(ChangeKind::DropFirst, "2")]), "https://x.example/{Order=1|drop-first:2}/{order|drop-first:2}?q={query}");
        assert_eq!(with_changes(url, "ORDER", &[]), "https://x.example/{Order=1}/{order}?q={query}");
        assert_eq!(Change::new(ChangeKind::Remove, "a|b}").written(), "remove:ab", "nothing that would end it");
        assert_eq!(Change::new(ChangeKind::DropFirst, "").written(), "drop-first");
        let problem = |url: &str| check_link(link("A", "", url), &[], &[]).unwrap_err();
        assert_eq!(problem("x.example/{a}/{b|bogus}"), (Field::Change(1), "“bogus” in {b} isn't a change Orbit knows.".to_string()));
        assert_eq!(problem("x.example/{a|drop-first}").0, Field::Change(0), "it needs a number");
        assert_eq!(problem("x.example/{a|drop-first:two}").0, Field::Change(0));
        assert_eq!(problem("x.example/{a|before:}").0, Field::Change(0), "it needs some text");
        assert_eq!(check_link(link("A", "", "x.example/{a|drop-first:2}"), &[], &[]).unwrap().url, "https://x.example/{a|drop-first:2}");
        assert_eq!(link_probe("https://x/{a|drop-first:2}"), "https://x/x");
    }

    #[test]
    fn missing_values_are_found_and_defaults_count() {
        let url = "https://x.example/{city=London}/{query}";
        assert_eq!(missing_param(url, &[]), Some(1));
        assert_eq!(missing_param(url, &[String::new(), "  ".into()]), Some(1));
        assert_eq!(missing_param(url, &[String::new(), "rain".into()]), None);
    }

    #[test]
    fn typed_words_fill_blanks_with_the_last_taking_the_rest() {
        assert_eq!(split_args("  rust async  ", 1), ["rust async"]);
        assert_eq!(split_args("london next week", 2), ["london", "next week"]);
        assert_eq!(split_args("london", 3), ["london"]);
        assert!(split_args("", 2).is_empty());
        assert_eq!(link_probe("https://x/{a}/{b=1}?q={query}"), "https://x/x/x?q=x");
    }

    #[test]
    fn an_alias_belongs_to_one_item() {
        let mut first = link("First", "g", "https://a.example");
        first.id = "one".into();
        let existing = [first.clone()];
        assert_eq!(check_link(link("Second", "G", "https://b.example"), &existing, &[]).unwrap_err().0, Field::Alias);
        assert!(check_link(first, &existing, &[]).is_ok(), "keeping its own is fine");
    }

    #[test]
    fn ids_stay_unique_and_stay_put() {
        let mut taken = link("Docs", "", "https://a.example");
        taken.id = "link-docs".into();
        let existing = [taken.clone()];
        assert_eq!(check_link(link("Docs", "", "https://b.example"), &existing, &[]).unwrap().id, "link-docs-2");
        assert_eq!(check_link(taken, &existing, &[]).unwrap().id, "link-docs");
    }

    #[test]
    fn commands_need_a_name_and_a_program() {
        let command = |name: &str, program: &str| CustomCommand {
            id: String::new(),
            name: name.into(),
            program: program.into(),
            arguments: " --x ".into(),
            working_dir: String::new(),
            alias: String::new(),
        };
        assert_eq!(check_command(command("", "a.exe"), &[], &[]).unwrap_err().0, Field::Name);
        assert_eq!(check_command(command("A", " "), &[], &[]).unwrap_err().0, Field::Target);
        let saved = check_command(command("Build It", "\"C:\\a b\\c.exe\""), &[], &[]).unwrap();
        assert_eq!(saved.program, "C:\\a b\\c.exe");
        assert_eq!(saved.arguments, "--x");
        assert_eq!(saved.id, "cmd-build-it");
    }
}
