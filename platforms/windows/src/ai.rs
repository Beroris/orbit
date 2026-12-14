//! AI, with the user's own key: questions typed in the launcher go to the provider they chose
//! (Anthropic, OpenAI or OpenRouter with a key, or Ollama on this PC with none) and the answer is
//! written under the question as it arrives, in one thread.
//!
//! The key is never on screen and never in settings.json. It's taken from the clipboard once, when
//! the user asks, the clipboard is cleared and Orbit's clipboard history forgets it, and it's kept
//! in `ai-key.bin`, encrypted with Windows' DPAPI so only this Windows account can read it. Which
//! provider and model are in `ai.json`. The chat itself is only in memory, and goes when Orbit
//! quits or "New Chat" is chosen.

use crate::http;
use orbit_core::extension::{ActionKind, Item, ItemAction, Message};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Where `ai.json` and `ai-key.bin` are kept: Orbit's data folder.
static DIR: OnceLock<PathBuf> = OnceLock::new();
static CHAT: Mutex<Chat> = Mutex::new(Chat { turns: Vec::new(), asked: 0, stop: None, models: None, picking: 0, loading: false, preview_model: String::new() });
/// The provider and model in use, once read. See [`ready`].
static READY: Mutex<Option<Option<Setup>>> = Mutex::new(None);
/// Held while the setup or the key is changed, or looked at and then changed, so that a model
/// found for a question can't be saved over a setup that was forgotten or changed in between.
static SETUP_CHANGE: Mutex<()> = Mutex::new(());

fn changing_setup() -> std::sync::MutexGuard<'static, ()> {
    SETUP_CHANGE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
/// The most of the chat that's sent with a new question, and kept.
const CONTEXT_TURNS: usize = 12;
const KEPT_TURNS: usize = 40;
/// How long a model may take to start answering.
const ANSWER_WAIT_MS: u32 = 180_000;
const MOST_BYTES: usize = 8 * 1024 * 1024;
/// The launcher is told of more of an answer no more often than this: about thirty times a second.
const POKE_EVERY: Duration = Duration::from_millis(33);

const SYSTEM: &str = "You are answering a question typed into Orbit, a keyboard launcher on Windows. \
Answer directly and briefly, as plain text: the answer is shown as plain text in a small window, so \
use short paragraphs and simple lists, and no tables, headings or other Markdown. Use code blocks \
only for code.";

pub fn set_dir(dir: &Path) {
    let _ = DIR.set(dir.to_path_buf());
}

fn dir() -> Option<&'static Path> {
    DIR.get().map(PathBuf::as_path)
}

/// This chat, and what's going on in it.
struct Chat {
    /// Oldest first.
    turns: Vec<Turn>,
    /// How many questions have been asked. The newest one's id.
    asked: u64,
    /// Raised to stop the answer that's on its way.
    stop: Option<Arc<AtomicBool>>,
    /// The provider's models, while one is being chosen: the list shows them rather than the thread.
    models: Option<Vec<String>>,
    /// Counts each time the list of models is asked for or left, so one that arrives after it was
    /// left isn't shown.
    picking: u64,
    /// The list of models has been asked for and hasn't come yet. The box is for finding a model
    /// by name already, so what's typed meanwhile isn't a question.
    loading: bool,
    /// The model a hidden preview names, which has no settings to say.
    preview_model: String,
}

/// How a question stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Its answer is on its way.
    Waiting,
    Done,
    /// The user stopped it. What had arrived is kept.
    Stopped,
    /// It went wrong, and the answer says how.
    Failed,
}

struct Turn {
    id: u64,
    question: String,
    answer: String,
    model: String,
    state: State,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    Anthropic,
    OpenAi,
    OpenRouter,
    Ollama,
}

impl Provider {
    const ALL: [Provider; 4] = [Provider::Anthropic, Provider::OpenAi, Provider::OpenRouter, Provider::Ollama];

    fn id(self) -> &'static str {
        match self {
            Provider::Anthropic => "anthropic",
            Provider::OpenAi => "openai",
            Provider::OpenRouter => "openrouter",
            Provider::Ollama => "ollama",
        }
    }

    fn from_id(id: &str) -> Option<Provider> {
        Provider::ALL.into_iter().find(|provider| provider.id() == id)
    }

    pub fn name(self) -> &'static str {
        match self {
            Provider::Anthropic => "Anthropic",
            Provider::OpenAi => "OpenAI",
            Provider::OpenRouter => "OpenRouter",
            Provider::Ollama => "Ollama",
        }
    }

    fn base(self) -> &'static str {
        match self {
            Provider::Anthropic => "https://api.anthropic.com/v1",
            Provider::OpenAi => "https://api.openai.com/v1",
            Provider::OpenRouter => "https://openrouter.ai/api/v1",
            Provider::Ollama => "http://127.0.0.1:11434/v1",
        }
    }

    fn key_page(self) -> &'static str {
        match self {
            Provider::Anthropic => "https://console.anthropic.com/settings/keys",
            Provider::OpenAi => "https://platform.openai.com/api-keys",
            Provider::OpenRouter => "https://openrouter.ai/settings/keys",
            Provider::Ollama => "https://ollama.com/download",
        }
    }

    /// The model used until another is chosen. `None` takes the first the provider lists.
    fn default_model(self) -> Option<&'static str> {
        match self {
            Provider::Anthropic => Some("claude-opus-5-5"),
            Provider::OpenRouter => Some("openrouter/auto"),
            Provider::OpenAi | Provider::Ollama => None,
        }
    }

    /// The provider a key is for, from how it starts.
    fn of_key(key: &str) -> Option<Provider> {
        if key.starts_with("sk-ant-") {
            Some(Provider::Anthropic)
        } else if key.starts_with("sk-or-") {
            Some(Provider::OpenRouter)
        } else if key.starts_with("sk-") {
            Some(Provider::OpenAi)
        } else {
            None
        }
    }
}

/// Which provider and model, from `ai.json`.
#[derive(Clone, Debug, PartialEq)]
struct Setup {
    provider: Provider,
    model: String,
}

fn read_setup() -> Option<Setup> {
    let text = std::fs::read_to_string(dir()?.join("ai.json")).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let provider = Provider::from_id(value.get("provider")?.as_str()?)?;
    let model = value.get("model").and_then(Value::as_str).unwrap_or("").to_string();
    Some(Setup { provider, model })
}

/// The provider and model to ask, once there's a key for it or it needs none. It's read once and
/// remembered, since the launcher asks on every key typed. Whatever changes it forgets it.
fn ready() -> Option<Setup> {
    let mut kept = READY.lock().ok()?;
    if kept.is_none() {
        *kept = Some(read_setup().filter(|setup| setup.provider == Provider::Ollama || read_key().is_some()));
    }
    kept.clone().flatten()
}

fn forget_ready() {
    if let Ok(mut kept) = READY.lock() {
        *kept = None;
    }
}

fn write_setup(setup: &Setup) -> Result<(), String> {
    forget_ready();
    let dir = dir().ok_or("Orbit has no data folder.")?;
    let json = json!({ "provider": setup.provider.id(), "model": setup.model }).to_string();
    crate::util::write_atomic(&dir.join("ai.json"), json.as_bytes()).map_err(|_| "Couldn't save the AI settings.".to_string())
}

// --- The key, kept with DPAPI ------------------------------------------------------------------

fn protect(data: &[u8], encrypt: bool) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData};
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        let done = if encrypt {
            CryptProtectData(&input, windows::core::w!("Orbit AI key"), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        };
        if done.is_err() || output.pbData.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(output.pbData as *mut core::ffi::c_void)));
        Some(bytes)
    }
}

fn key_path() -> Option<PathBuf> {
    dir().map(|dir| dir.join("ai-key.bin"))
}

fn read_key() -> Option<String> {
    let sealed = std::fs::read(key_path()?).ok()?;
    String::from_utf8(protect(&sealed, false)?).ok().filter(|key| !key.is_empty())
}

fn write_key(key: &str) -> Result<(), String> {
    forget_ready();
    let path = key_path().ok_or("Orbit has no data folder.")?;
    let sealed = protect(key.as_bytes(), true).ok_or("Windows couldn't encrypt the key.")?;
    crate::util::write_atomic(&path, &sealed).map_err(|_| "Couldn't save the key.".to_string())
}

/// Forgets the key, the provider and the chat.
pub fn forget() {
    let _changing = changing_setup();
    if let Some(path) = key_path() {
        let _ = std::fs::remove_file(path);
    }
    if let Some(dir) = dir() {
        let _ = std::fs::remove_file(dir.join("ai.json"));
    }
    forget_ready();
    new_chat();
}

/// What Settings says about AI.
pub fn status() -> String {
    match read_setup() {
        Some(setup) if setup.provider == Provider::Ollama => format!("Using Ollama on this PC{}.", model_words(&setup.model)),
        Some(setup) if read_key().is_some() => format!("Using {}{}, with your key.", setup.provider.name(), model_words(&setup.model)),
        _ => "Not set up. Press Tab in the launcher's empty search to choose a provider.".into(),
    }
}

fn model_words(model: &str) -> String {
    if model.is_empty() { String::new() } else { format!(" ({model})") }
}

/// Whether there's a key or provider to forget.
pub fn is_set_up() -> bool {
    read_setup().is_some() || key_path().is_some_and(|path| path.is_file())
}

/// Takes a key copied from a provider's site: checks it, keeps it and says what to say. The
/// caller clears the clipboard and drops the key from clipboard history.
pub fn take_key(copied: Option<String>) -> Result<String, String> {
    let key = copied.map(|text| text.trim().to_string()).unwrap_or_default();
    if key.is_empty() {
        return Err("Copy your API key first, then choose this again.".into());
    }
    if key.len() > 400 || key.chars().any(char::is_whitespace) {
        return Err("What's copied isn't an API key. Copy just the key, then choose this again.".into());
    }
    let provider = Provider::of_key(&key).ok_or("That doesn't look like an Anthropic, OpenAI or OpenRouter key. Their keys start with sk-.")?;
    let _changing = changing_setup();
    write_key(&key)?;
    let model = provider.default_model().unwrap_or("").to_string();
    write_setup(&Setup { provider, model })?;
    Ok(format!("Your {} key is saved, encrypted for your Windows account. Ask away.", provider.name()))
}

pub fn use_ollama() -> Result<String, String> {
    let _changing = changing_setup();
    forget_ready();
    if let Some(path) = key_path() {
        let _ = std::fs::remove_file(path);
    }
    write_setup(&Setup { provider: Provider::Ollama, model: String::new() })?;
    Ok("Using Ollama on this PC. Ask away.".into())
}

// --- Asking ------------------------------------------------------------------------------------

fn auth_headers(provider: Provider, key: Option<&str>) -> Vec<String> {
    let mut headers = vec!["Content-Type: application/json".to_string()];
    match (provider, key) {
        (Provider::Anthropic, Some(key)) => {
            headers.push(format!("x-api-key: {key}"));
            headers.push("anthropic-version: 2026-10-21".into());
        }
        (_, Some(key)) => headers.push(format!("Authorization: Bearer {key}")),
        (_, None) => {}
    }
    if provider == Provider::OpenRouter {
        headers.push("X-Title: Orbit".into());
    }
    headers
}

/// The provider's own words for what went wrong, or Orbit's.
fn problem(provider: Provider, status: u32, body: &Value) -> String {
    let said = body.get("error").and_then(|error| error.get("message").and_then(Value::as_str).or_else(|| error.as_str())).unwrap_or("");
    let kind = body.pointer("/error/type").and_then(Value::as_str).unwrap_or("");
    match status {
        401 | 403 => format!("{} didn't accept the key. Choose Forget Key, then add a new one.", provider.name()),
        404 if said.is_empty() => "That model isn't there. Choose another with Change Model.".into(),
        429 => format!("{} says to slow down, or the account is out of credit.", provider.name()),
        529 => format!("{} is busy right now. Ask again in a moment.", provider.name()),
        _ if kind == "overloaded_error" => format!("{} is busy right now. Ask again in a moment.", provider.name()),
        _ if !said.is_empty() => said.chars().take(240).collect(),
        _ => format!("{} answered {status}.", provider.name()),
    }
}

/// Why nothing came back at all.
fn unreachable(why: http::Failure, provider: Provider) -> String {
    match (why, provider) {
        (http::Failure::Unreachable, Provider::Ollama) => "Ollama isn't running on this PC. Start it, then try again.".to_string(),
        (http::Failure::Unreachable, _) => format!("Couldn't reach {}. Check your connection.", provider.name()),
        (http::Failure::TooBig, _) => "The answer was too long to show.".to_string(),
        (http::Failure::BadAddress, _) => "That provider's address is wrong.".to_string(),
    }
}

fn send(provider: Provider, key: Option<&str>, path: &str, body: Option<&Value>) -> Result<Value, String> {
    let url = format!("{}{path}", provider.base());
    let body = body.map(Value::to_string);
    let method = if body.is_some() { "POST" } else { "GET" };
    let answer = http::request(method, &url, &auth_headers(provider, key), body.as_deref().map(str::as_bytes), ANSWER_WAIT_MS, MOST_BYTES).map_err(|why| unreachable(why, provider))?;
    let value: Value = serde_json::from_slice(&answer.body).unwrap_or(Value::Null);
    if answer.status != 200 {
        return Err(problem(provider, answer.status, &value));
    }
    Ok(value)
}

/// The models a provider offers, newest first where it says.
fn models(provider: Provider, key: Option<&str>) -> Result<Vec<String>, String> {
    let path = if provider == Provider::Anthropic { "/models?limit=100" } else { "/models" };
    let answer = send(provider, key, path, None)?;
    let mut listed: Vec<(i64, String)> = answer
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|model| Some((model.get("created").and_then(Value::as_i64).unwrap_or(0), model.get("id").and_then(Value::as_str)?.to_string())))
        .collect();
    if provider == Provider::OpenAi {
        newest_chat_models(&mut listed);
    }
    Ok(listed.into_iter().map(|(_, id)| id).collect())
}

/// Of all that OpenAI lists, those that answer chat, the newest made first. By name, the "o"
/// models that think before they answer would come ahead of every "gpt" one.
fn newest_chat_models(listed: &mut Vec<(i64, String)>) {
    listed.retain(|(_, id)| openai_chat_model(id));
    listed.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
}

/// OpenAI lists every model it has. These answer chat.
fn openai_chat_model(id: &str) -> bool {
    let chat = id.starts_with("gpt-") || id.starts_with("chatgpt-") || (id.starts_with('o') && id.chars().nth(1).is_some_and(|c| c.is_ascii_digit()));
    let not = ["audio", "realtime", "transcribe", "tts", "image", "search", "embedding", "instruct", "codex", "pro", "deep-research", "computer"];
    // Dated copies, such as gpt-5-2025-08-07, are left out: the plain name is the same model.
    let dated = id.rsplit('-').take(3).all(|part| part.chars().all(|c| c.is_ascii_digit())) && id.matches('-').count() >= 3;
    chat && !not.iter().any(|word| id.contains(word)) && !dated
}

/// The model to ask: the one chosen, or else the provider's first, which is then the one chosen
/// unless `stop` was raised meanwhile or the setup is no longer the one this started from: a
/// question that was stopped doesn't bring back a setup that was forgotten or changed since.
fn model_for(setup: &Setup, key: Option<&str>, stop: &AtomicBool) -> Result<String, String> {
    if !setup.model.is_empty() {
        return Ok(setup.model.clone());
    }
    let listed = models(setup.provider, key)?;
    let first = first_choice(setup.provider, &listed).ok_or_else(|| match setup.provider {
        Provider::Ollama => "Ollama has no models yet. Run ollama pull with one, such as llama3.2.".to_string(),
        provider => format!("{} lists no models for this key.", provider.name()),
    })?;
    let _changing = changing_setup();
    if !stop.load(Ordering::Relaxed) && ready().as_ref() == Some(setup) {
        let _ = write_setup(&Setup { provider: setup.provider, model: first.clone() });
    }
    Ok(first)
}

/// The model to start on, of those a provider lists. OpenAI's small models often come out a
/// little after the full one they belong to, so the newest isn't taken when it's one of those.
fn first_choice(provider: Provider, listed: &[String]) -> Option<String> {
    let small = |id: &&String| provider == Provider::OpenAi && (id.contains("-mini") || id.contains("-nano"));
    listed.iter().find(|id| !small(id)).or(listed.first()).cloned()
}

/// Models that take Anthropic's server-side fallback when a safety check declines a request.
fn takes_fallbacks(model: &str) -> bool {
    ["claude-fable-5-2", "claude-fable-5-1", "claude-opus-5-5", "claude-opus-5", "claude-sonnet-5-5"].contains(&model)
}

/// An answer on its way arrives as lines of text, each event's on a line that starts `data:`.
/// The lines come in pieces cut anywhere, even inside a letter, so they're put back together here.
#[derive(Default)]
struct Events {
    line: Vec<u8>,
}

impl Events {
    /// What follows `data:` on every line that `bytes` finishes.
    fn feed(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut out = Vec::new();
        for &byte in bytes {
            if byte != b'\n' {
                self.line.push(byte);
                continue;
            }
            if let Some(data) = String::from_utf8_lossy(&self.line).trim_end_matches('\r').strip_prefix("data:") {
                out.push(data.trim_start().to_string());
            }
            self.line.clear();
        }
        out
    }
}

/// What one event of an answer on its way holds.
#[derive(Debug, PartialEq)]
enum Step {
    /// More of the answer.
    Text(String),
    /// It went wrong, in words to show.
    Problem(String),
    Nothing,
}

fn step(provider: Provider, data: &str) -> Step {
    let Ok(value) = serde_json::from_str::<Value>(data) else { return Step::Nothing };
    let text = |path: &str| value.pointer(path).and_then(Value::as_str).filter(|text| !text.is_empty()).map(str::to_string);
    if provider != Provider::Anthropic {
        // OpenAI's shape, which OpenRouter and Ollama speak too.
        if value.get("error").is_some() {
            return Step::Problem(problem(provider, 200, &value));
        }
        return text("/choices/0/delta/content").map_or(Step::Nothing, Step::Text);
    }
    match value.get("type").and_then(Value::as_str) {
        // Only the answer's own words. A model's thinking comes as blocks of other kinds.
        Some("content_block_delta") if value.pointer("/delta/type").and_then(Value::as_str) == Some("text_delta") => text("/delta/text").map_or(Step::Nothing, Step::Text),
        Some("message_delta") if value.pointer("/delta/stop_reason").and_then(Value::as_str) == Some("refusal") => Step::Problem("The model declined to answer that.".into()),
        Some("error") => Step::Problem(problem(provider, 200, &value)),
        _ => Step::Nothing,
    }
}

/// Asks, and hands the answer to `each` as it's written. `each` says whether to go on, and
/// `stop` ends it between any two pieces that arrive, whether or not they hold words: a model
/// can think for a while with nothing to show.
fn ask_provider(setup: &Setup, key: Option<&str>, model: &str, history: &[(String, String)], question: &str, stop: &AtomicBool, each: &mut dyn FnMut(&str) -> bool) -> Result<(), String> {
    let provider = setup.provider;
    let mut messages = Vec::new();
    for (asked, answered) in history {
        messages.push(json!({ "role": "user", "content": asked }));
        messages.push(json!({ "role": "assistant", "content": answered }));
    }
    messages.push(json!({ "role": "user", "content": question }));
    let mut headers = auth_headers(provider, key);
    let (path, body) = if provider == Provider::Anthropic {
        let mut body = json!({ "model": model, "max_tokens": 16000, "stream": true, "system": SYSTEM, "messages": messages });
        if takes_fallbacks(model) {
            body["fallbacks"] = json!("default");
            headers.push("anthropic-beta: server-side-fallback-2026-07-01".into());
        }
        ("/messages", body)
    } else {
        messages.insert(0, json!({ "role": "system", "content": SYSTEM }));
        ("/chat/completions", json!({ "model": model, "stream": true, "messages": messages }))
    };
    let url = format!("{}{path}", provider.base());
    let text = body.to_string();
    let mut events = Events::default();
    let mut wrong: Option<String> = None;
    let answer = http::request_streamed("POST", &url, &headers, Some(text.as_bytes()), ANSWER_WAIT_MS, MOST_BYTES, &mut |bytes| {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        for data in events.feed(bytes) {
            match step(provider, &data) {
                Step::Text(more) => {
                    if !each(&more) {
                        return false;
                    }
                }
                Step::Problem(why) => {
                    wrong = Some(why);
                    return false;
                }
                Step::Nothing => {}
            }
        }
        true
    })
    .map_err(|why| unreachable(why, provider))?;
    if answer.status != 200 {
        return Err(problem(provider, answer.status, &serde_json::from_slice(&answer.body).unwrap_or(Value::Null)));
    }
    wrong.map_or(Ok(()), Err)
}

/// Runs `change` on the turn with this id, if it's still in the chat.
fn with_turn(id: u64, change: impl FnOnce(&mut Turn)) -> bool {
    let Ok(mut chat) = CHAT.lock() else { return false };
    match chat.turns.iter_mut().find(|turn| turn.id == id) {
        Some(turn) => {
            change(turn);
            true
        }
        None => false,
    }
}

/// Asks `question`, in a new chat if `fresh`. The question joins the thread at once, and its
/// answer is written into the thread as it arrives, on a thread of its own. `poke` tells the
/// launcher there's more to show, a few dozen times a second at most.
pub fn ask(question: &str, fresh: bool, poke: impl Fn() + Send + 'static) -> Result<(), String> {
    let question = question.trim().to_string();
    if question.is_empty() {
        return Err("Type a question first.".into());
    }
    let setup = ready().ok_or("Set up AI first.")?;
    let (id, stop, history) = {
        let mut chat = CHAT.lock().map_err(|_| "The chat can't be reached.".to_string())?;
        if chat.turns.last().is_some_and(|turn| turn.state == State::Waiting) {
            return Err("Still answering the last question.".into());
        }
        if fresh {
            chat.turns.clear();
        }
        // Only what was answered goes with the question: not what failed or was stopped.
        let mut history: Vec<(String, String)> = chat.turns.iter().filter(|turn| turn.state == State::Done).map(|turn| (turn.question.clone(), turn.answer.clone())).collect();
        history.drain(..history.len().saturating_sub(CONTEXT_TURNS));
        chat.asked += 1;
        let id = chat.asked;
        let stop = Arc::new(AtomicBool::new(false));
        chat.stop = Some(stop.clone());
        chat.turns.push(Turn { id, question: question.clone(), answer: String::new(), model: setup.model.clone(), state: State::Waiting });
        let extra = chat.turns.len().saturating_sub(KEPT_TURNS);
        chat.turns.drain(..extra);
        (id, stop, history)
    };
    let started = std::thread::Builder::new().name("orbit-ai".into()).spawn(move || {
        let key = read_key();
        let asked = if setup.provider != Provider::Ollama && key.is_none() {
            Err("Your key is gone. Choose Forget Key, then add it again.".to_string())
        } else {
            model_for(&setup, key.as_deref(), &stop).and_then(|model| {
                with_turn(id, |turn| turn.model = model.clone());
                if stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let mut poked: Option<Instant> = None;
                ask_provider(&setup, key.as_deref(), &model, &history, &question, &stop, &mut |more| {
                    // Stopped, or gone with its chat: the rest isn't read, and what was on its
                    // way when it stopped isn't added.
                    let mut added = false;
                    with_turn(id, |turn| {
                        if turn.state == State::Waiting {
                            turn.answer.push_str(more);
                            added = true;
                        }
                    });
                    if !added {
                        return false;
                    }
                    if poked.is_none_or(|at| at.elapsed() >= POKE_EVERY) {
                        poked = Some(Instant::now());
                        poke();
                    }
                    true
                })
            })
        };
        with_turn(id, |turn| {
            if turn.state != State::Waiting {
                return;
            }
            match asked {
                Ok(()) if turn.answer.trim().is_empty() => (turn.state, turn.answer) = (State::Failed, "The model gave no answer.".into()),
                Ok(()) => (turn.state, turn.answer) = (State::Done, turn.answer.trim().to_string()),
                Err(why) => (turn.state, turn.answer) = (State::Failed, why),
            }
        });
        poke();
    });
    if started.is_err() {
        with_turn(id, |turn| (turn.state, turn.answer) = (State::Failed, "Couldn't start asking.".into()));
    }
    Ok(())
}

/// Asks the last question again, when it failed or was stopped. The new try takes its place.
pub fn ask_again(poke: impl Fn() + Send + 'static) -> Result<(), String> {
    let question = {
        let mut chat = CHAT.lock().map_err(|_| "The chat can't be reached.".to_string())?;
        match chat.turns.last() {
            Some(turn) if matches!(turn.state, State::Failed | State::Stopped) => chat.turns.pop().map(|turn| turn.question),
            _ => None,
        }
    };
    ask(&question.ok_or("There's nothing to ask again.")?, false, poke)
}

/// Stops the answer on its way. What had arrived stays.
pub fn stop() {
    let Ok(mut chat) = CHAT.lock() else { return };
    if let Some(stop) = chat.stop.take() {
        stop.store(true, Ordering::Relaxed);
    }
    if let Some(turn) = chat.turns.last_mut().filter(|turn| turn.state == State::Waiting) {
        turn.state = State::Stopped;
        turn.answer = turn.answer.trim().to_string();
    }
}

/// Starts again with an empty thread.
pub fn new_chat() {
    stop();
    if let Ok(mut chat) = CHAT.lock() {
        chat.turns.clear();
        chat.models = None;
    }
}

/// Uses `model` from now on, and goes back from the list of them to the thread.
pub fn use_model(model: &str) -> Result<(), String> {
    {
        let _changing = changing_setup();
        let setup = ready().ok_or("Set up AI first.")?;
        write_setup(&Setup { provider: setup.provider, model: model.to_string() })?;
    }
    leave_models();
    Ok(())
}

/// Whether the list of models is what's showing, or on its way, rather than the thread.
pub fn picking() -> bool {
    CHAT.lock().is_ok_and(|chat| chat.models.is_some() || chat.loading)
}

pub fn leave_models() {
    if let Ok(mut chat) = CHAT.lock() {
        chat.models = None;
        chat.loading = false;
        chat.picking += 1;
    }
}

// --- The thread, and the rows around it --------------------------------------------------------

/// The chat as the launcher draws it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Thread {
    pub turns: Vec<Said>,
    /// The model that answers, by its short name. Empty until one is known.
    pub model: String,
}

/// One question, and what has come back for it so far. For one that failed, `answer` says why.
#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    pub question: String,
    pub answer: String,
    pub state: State,
}

pub fn thread() -> Thread {
    let chosen = ready().map(|setup| setup.model).unwrap_or_default();
    let Ok(chat) = CHAT.lock() else { return Thread::default() };
    let model = [chosen, chat.preview_model.clone(), chat.turns.last().map(|turn| turn.model.clone()).unwrap_or_default()].into_iter().find(|model| !model.is_empty()).unwrap_or_default();
    Thread {
        turns: chat.turns.iter().map(|turn| Said { question: turn.question.clone(), answer: turn.answer.clone(), state: turn.state }).collect(),
        model: if model.is_empty() { model } else { short_model(&model) },
    }
}

fn callback(title: &str, id: &str, icon: &str) -> ItemAction {
    ItemAction { title: title.into(), kind: ActionKind::Callback(id.into()), shortcut: None, icon: Some(icon.into()) }
}

fn open(title: &str, target: &str) -> ItemAction {
    ItemAction { title: title.into(), kind: ActionKind::Open(target.into()), shortcut: None, icon: Some("globe".into()) }
}

/// The rows to set AI up with.
fn setup_items() -> Vec<Item> {
    let mut items = vec![
        Item {
            id: "key".into(),
            title: "Use the API key you copied".into(),
            subtitle: "Anthropic, OpenAI or OpenRouter. Copy your key first, then press Enter".into(),
            actions: vec![callback("Use Copied Key", "key", "key")],
            section: "Set up AI".into(),
            ..Item::default()
        },
        Item {
            id: "ollama".into(),
            title: "Use Ollama on this PC".into(),
            subtitle: "Runs models on your own computer, with no key".into(),
            actions: vec![callback("Use Ollama", "ollama", "check"), open("Get Ollama", Provider::Ollama.key_page())],
            section: "Set up AI".into(),
            ..Item::default()
        },
    ];
    for provider in [Provider::Anthropic, Provider::OpenAi, Provider::OpenRouter] {
        items.push(Item {
            id: format!("get-{}", provider.id()),
            title: format!("Get an {} key", provider.name()),
            subtitle: "Opens the page where you make one".into(),
            actions: vec![open("Open Page", provider.key_page())],
            section: "Get a key".into(),
            ..Item::default()
        });
    }
    items
}

/// The thread is drawn from [`thread`], not listed. This is the one row behind it: what Enter and
/// the actions do just now, which depends on what's typed and on how the last question went.
/// Its id says which: `thread:ask`, `thread:wait`, `thread:again`, `thread:rest` or `thread:empty`.
fn thread_item(query: &str) -> Item {
    let typed = query.trim();
    let (count, last, answered) = CHAT.lock().map_or((0, None, None), |chat| {
        let answered = chat.turns.iter().rev().find(|turn| turn.state == State::Done).map(|turn| turn.answer.clone());
        (chat.turns.len(), chat.turns.last().map(|turn| turn.state), answered)
    });
    let mut actions = Vec::new();
    let id = if last == Some(State::Waiting) {
        // Only this, so that Enter on the next question, typed meanwhile, doesn't cut the answer off.
        actions.push(callback("Stop", "stop", "pause"));
        "thread:wait"
    } else if !typed.is_empty() {
        actions.push(callback("Ask", "ask", "play"));
        if count > 0 {
            actions.push(callback("Ask in a New Chat", "ask-new", "add"));
        }
        "thread:ask"
    } else if matches!(last, Some(State::Failed | State::Stopped)) {
        actions.push(callback("Ask Again", "again", "refresh"));
        "thread:again"
    } else if count == 0 {
        "thread:empty"
    } else {
        "thread:rest"
    };
    if id != "thread:wait" {
        if let Some(answer) = answered.filter(|_| typed.is_empty()) {
            actions.push(ItemAction { title: "Copy Answer".into(), kind: ActionKind::Copy(answer.clone()), shortcut: None, icon: Some("copy".into()) });
            actions.push(ItemAction { title: "Paste Answer".into(), kind: ActionKind::Paste(answer), shortcut: None, icon: Some("paste".into()) });
            actions.push(ItemAction { title: "Copy Whole Chat".into(), kind: ActionKind::Copy(whole_chat()), shortcut: None, icon: Some("text".into()) });
        }
        if count > 0 {
            actions.push(ItemAction { shortcut: Some("Ctrl+N".into()), ..callback("New Chat", "new", "add") });
        }
        actions.push(callback("Change Model", "models", "settings"));
        actions.push(callback("Forget Key", "forget", "trash"));
    }
    Item { id: id.into(), title: if typed.is_empty() { "AI".into() } else { typed.chars().take(80).collect() }, actions, ..Item::default() }
}

/// Every question that was answered, with its answer, as text to keep.
fn whole_chat() -> String {
    let Ok(chat) = CHAT.lock() else { return String::new() };
    chat.turns.iter().filter(|turn| turn.state == State::Done).map(|turn| format!("{}\n\n{}", turn.question, turn.answer)).collect::<Vec<_>>().join("\n\n\n")
}

/// "claude-opus-5-5" stays; "anthropic/claude-x" loses its maker.
fn short_model(model: &str) -> String {
    if model.is_empty() { "the model".into() } else { model.rsplit('/').next().unwrap_or(model).to_string() }
}

/// The models to choose from whose names have what's typed in them.
fn model_items(setup: &Setup, ids: &[String], query: &str) -> Vec<Item> {
    let typed = query.trim().to_lowercase();
    ids.iter()
        .filter(|model| typed.is_empty() || model.to_lowercase().contains(&typed))
        .take(orbit_core::extension::MAX_ITEMS)
        .map(|model| Item {
            id: format!("model-{model}"),
            accessory: if *model == setup.model { "In use".into() } else { String::new() },
            actions: vec![callback("Use This Model", &format!("model:{model}"), "check")],
            title: model.clone(),
            section: format!("{} models", setup.provider.name()),
            ..Item::default()
        })
        .collect()
}

/// What the launcher shows for what's typed: the rows to set AI up with, the models while one is
/// being chosen, and otherwise the thread's one row. Answers at once: nothing is asked online.
pub fn search(id: u64, query: &str) -> Message {
    let Some(setup) = ready() else {
        return Message::Items { id, items: setup_items(), empty: None, filters: Vec::new() };
    };
    let (picking, loading) = CHAT.lock().map_or((None, false), |chat| (chat.models.clone(), chat.loading));
    if loading {
        // Nothing to choose yet, and nothing to ask: Enter does nothing until the list is here.
        return Message::Items { id, items: Vec::new(), empty: Some("Getting the models\u{2026}".into()), filters: Vec::new() };
    }
    let items = match picking {
        Some(ids) => model_items(&setup, &ids, query),
        None => vec![thread_item(query)],
    };
    Message::Items { id, items, empty: Some("No model has that in its name".into()), filters: Vec::new() }
}

/// The one thing that has to go online before it can answer: the list of models to choose from.
/// Everything else an action does is done at once by the launcher, with the functions above.
pub fn action(action: &str, id: u64, post: impl FnOnce(Message) + Send + 'static) {
    let action = action.to_string();
    // Asked for from here on. Leaving the list, or AI, before it arrives calls it off.
    let wanted = CHAT.lock().map_or(0, |mut chat| {
        chat.picking += 1;
        chat.loading = action == "models";
        chat.picking
    });
    let _ = std::thread::Builder::new().name("orbit-ai".into()).spawn(move || {
        let said = match action.as_str() {
            "models" => match list_models(wanted) {
                // Called off meanwhile: the list was left, so there's nothing to show or to say.
                None => return,
                Some(Ok(())) => Ok(search(id, "")),
                Some(Err(why)) => Err(why),
            },
            _ => Err("AI can't do that.".into()),
        };
        post(said.unwrap_or_else(|message| Message::Error { id, message }));
    });
}

/// Fetches the list of models and keeps it for the launcher to show. None if it was called off
/// meanwhile: the list was left, so there's nothing to show and nothing to say.
fn list_models(wanted: u64) -> Option<Result<(), String>> {
    keep_models(wanted, fetch_models())
}

fn keep_models(wanted: u64, listed: Result<Vec<String>, String>) -> Option<Result<(), String>> {
    let mut chat = CHAT.lock().ok()?;
    if chat.picking != wanted {
        return None;
    }
    chat.loading = false;
    Some(listed.map(|ids| chat.models = Some(ids)))
}

fn fetch_models() -> Result<Vec<String>, String> {
    let setup = ready().ok_or("Set up AI first.")?;
    let key = read_key();
    let mut ids = models(setup.provider, key.as_deref())?;
    if setup.provider == Provider::OpenRouter && !ids.iter().any(|id| id == "openrouter/auto") {
        ids.insert(0, "openrouter/auto".into());
    }
    if ids.is_empty() {
        return Err(format!("{} lists no models.", setup.provider.name()));
    }
    Ok(ids)
}

/// What a hidden preview shows: the turns in `saved` as this chat, or the setup rows when there's
/// nothing saved. `saved` is `[{"question", "answer", "model", "state"}]`, where `state` is
/// `waiting`, `stopped` or `failed` for a turn that isn't answered, or `{"model", "turns"}` around
/// that list, which with no turns shows the empty thread. Nothing is asked.
pub fn preview(id: u64, query: &str, saved: &str) -> Message {
    let saved: Value = serde_json::from_str(saved).unwrap_or(Value::Null);
    let turns = saved.get("turns").or(Some(&saved)).and_then(Value::as_array).cloned().unwrap_or_default();
    let model = saved.get("model").and_then(Value::as_str).map(str::to_string).or_else(|| turns.last().map(|turn| str_of(turn, "model"))).unwrap_or_default();
    if turns.is_empty() && model.is_empty() {
        return Message::Items { id, items: setup_items(), empty: None, filters: Vec::new() };
    }
    if let Ok(mut chat) = CHAT.lock() {
        chat.preview_model = model;
        chat.turns = turns
            .iter()
            .enumerate()
            .map(|(at, turn)| Turn {
                id: at as u64 + 1,
                question: str_of(turn, "question"),
                answer: str_of(turn, "answer"),
                model: str_of(turn, "model"),
                state: match str_of(turn, "state").as_str() {
                    "waiting" => State::Waiting,
                    "stopped" => State::Stopped,
                    "failed" => State::Failed,
                    _ => State::Done,
                },
            })
            .collect();
        chat.asked = chat.turns.len() as u64;
    }
    Message::Items { id, items: vec![thread_item(query)], empty: None, filters: Vec::new() }
}

fn str_of(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The chat is one for the whole program, so the tests that fill it take turns.
    static ALONE: Mutex<()> = Mutex::new(());

    fn alone() -> std::sync::MutexGuard<'static, ()> {
        ALONE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn chat_of(turns: &[(&str, &str, State)]) {
        let mut chat = CHAT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        chat.models = None;
        chat.preview_model.clear();
        chat.turns = turns.iter().enumerate().map(|(at, (question, answer, state))| Turn { id: at as u64 + 1, question: (*question).into(), answer: (*answer).into(), model: "claude-opus-5-5".into(), state: *state }).collect();
        chat.asked = turns.len() as u64;
    }

    fn titles(item: &Item) -> Vec<&str> {
        item.actions.iter().map(|action| action.title.as_str()).collect()
    }

    #[test]
    fn keys_say_which_provider_they_are_for() {
        assert_eq!(Provider::of_key("sk-ant-api03-abc"), Some(Provider::Anthropic));
        assert_eq!(Provider::of_key("sk-or-v1-abc"), Some(Provider::OpenRouter));
        assert_eq!(Provider::of_key("sk-proj-abc"), Some(Provider::OpenAi));
        assert_eq!(Provider::of_key("hello"), None);
    }

    #[test]
    fn the_key_is_sealed_for_this_account_and_opened_again() {
        let sealed = protect(b"sk-ant-secret", true).expect("sealed");
        assert!(!sealed.windows(6).any(|part| part == b"secret"), "not readable on disk");
        assert_eq!(protect(&sealed, false).as_deref(), Some(&b"sk-ant-secret"[..]));
        assert_eq!(protect(b"garbage", false), None);
    }

    #[test]
    fn only_a_plain_key_is_taken() {
        assert!(take_key(None).is_err());
        assert!(take_key(Some("  ".into())).is_err());
        assert!(take_key(Some("sk-ant-one two".into())).is_err(), "a sentence isn't a key");
        assert!(take_key(Some("not a key".into())).is_err());
    }

    #[test]
    fn openai_models_are_newest_first() {
        let mut listed = vec![(100, "gpt-4o".to_string()), (300, "gpt-5.2".into()), (200, "o4-mini".into()), (400, "text-embedding-3-small".into()), (300, "gpt-5.2-mini".into())];
        newest_chat_models(&mut listed);
        let ids: Vec<&str> = listed.iter().map(|(_, id)| id.as_str()).collect();
        assert_eq!(ids, ["gpt-5.2-mini", "gpt-5.2", "o4-mini", "gpt-4o"], "by when each was made, not by name");
    }

    #[test]
    fn the_first_model_is_a_full_one_where_there_is_one() {
        let listed: Vec<String> = ["gpt-5.2-nano", "gpt-5.2-mini", "gpt-5.2", "o4-mini"].map(String::from).to_vec();
        assert_eq!(first_choice(Provider::OpenAi, &listed).as_deref(), Some("gpt-5.2"));
        assert_eq!(first_choice(Provider::OpenAi, &listed[..2]).as_deref(), Some("gpt-5.2-nano"), "a small one when that's all there is");
        assert_eq!(first_choice(Provider::Ollama, &["phi-mini".to_string(), "llama3.2".to_string()]).as_deref(), Some("phi-mini"), "Ollama's first is the one pulled");
        assert_eq!(first_choice(Provider::OpenAi, &[]), None);
    }

    #[test]
    fn openai_lists_only_chat_models() {
        for id in ["gpt-5", "gpt-5.2", "gpt-4o-mini", "o3", "o4-mini", "chatgpt-4o-latest"] {
            assert!(openai_chat_model(id), "{id}");
        }
        for id in ["text-embedding-3-small", "gpt-4o-realtime-preview", "whisper-1", "dall-e-3", "gpt-image-1", "gpt-5-2025-08-07", "gpt-5-pro", "omni-moderation-latest"] {
            assert!(!openai_chat_model(id), "{id}");
        }
    }

    #[test]
    fn unset_ai_offers_setup() {
        match search(3, "hello") {
            Message::Items { id, items, .. } => {
                assert_eq!(id, 3);
                assert_eq!(items[0].id, "key", "with no key, the first row takes one");
            }
            _ => panic!("expected items"),
        }
    }

    #[test]
    fn enter_does_what_fits_the_thread() {
        let _alone = alone();
        chat_of(&[]);
        let empty = thread_item("");
        assert_eq!(empty.id, "thread:empty");
        assert_eq!(titles(&empty), ["Change Model", "Forget Key"]);
        assert_eq!(titles(&thread_item("  What is 2+2? ")), ["Ask", "Change Model", "Forget Key"], "nothing to start over from yet");

        chat_of(&[("What is 2+2?", "4", State::Done)]);
        let rest = thread_item("");
        assert_eq!(rest.id, "thread:rest");
        assert_eq!(titles(&rest), ["Copy Answer", "Paste Answer", "Copy Whole Chat", "New Chat", "Change Model", "Forget Key"]);
        assert_eq!(rest.actions[0].kind, ActionKind::Copy("4".into()));
        let ask = thread_item("And 3+3?");
        assert_eq!((ask.id.as_str(), ask.title.as_str()), ("thread:ask", "And 3+3?"));
        assert_eq!(titles(&ask)[..2], ["Ask", "Ask in a New Chat"]);
        chat_of(&[]);
    }

    #[test]
    fn an_answer_on_its_way_can_only_be_stopped() {
        let _alone = alone();
        chat_of(&[("What is 2+2?", "4", State::Done), ("And 3+3?", "It's ", State::Waiting)]);
        for typed in ["", "the next question"] {
            let item = thread_item(typed);
            assert_eq!(item.id, "thread:wait");
            assert_eq!(titles(&item), ["Stop"], "Enter on what's typed meanwhile doesn't ask, or stop");
        }
        stop();
        let shown = thread();
        assert_eq!(shown.turns[1], Said { question: "And 3+3?".into(), answer: "It's".into(), state: State::Stopped }, "what had arrived stays");
        let again = thread_item("");
        assert_eq!(again.id, "thread:again");
        assert_eq!(titles(&again)[..2], ["Ask Again", "Copy Answer"], "the answer before it can still be copied");
        assert_eq!(again.actions[1].kind, ActionKind::Copy("4".into()));
        chat_of(&[]);
    }

    #[test]
    fn only_what_was_answered_is_kept_as_the_chat() {
        let _alone = alone();
        chat_of(&[("One?", "1", State::Done), ("Two?", "Couldn't reach Anthropic.", State::Failed), ("Three?", "3", State::Done)]);
        assert_eq!(whole_chat(), "One?\n\n1\n\n\nThree?\n\n3");
        new_chat();
        assert!(thread().turns.is_empty());
    }

    #[test]
    fn models_are_narrowed_by_what_is_typed() {
        let setup = Setup { provider: Provider::OpenRouter, model: "openai/gpt-5".into() };
        let ids: Vec<String> = ["openrouter/auto", "anthropic/claude-opus-5-5", "openai/gpt-5", "openai/gpt-5-mini"].map(String::from).to_vec();
        assert_eq!(model_items(&setup, &ids, "").len(), 4);
        let found = model_items(&setup, &ids, " GPT ");
        assert_eq!(found.iter().map(|item| item.title.as_str()).collect::<Vec<_>>(), ["openai/gpt-5", "openai/gpt-5-mini"]);
        assert_eq!(found[0].accessory, "In use");
        assert_eq!(found[0].actions[0].kind, ActionKind::Callback("model:openai/gpt-5".into()));
    }

    #[test]
    fn a_list_of_models_that_was_left_is_not_kept() {
        let _alone = alone();
        let ask = || {
            let mut chat = CHAT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            chat.picking += 1;
            chat.loading = true;
            chat.picking
        };
        let wanted = ask();
        assert!(picking(), "the box is for finding a model from the moment the list is asked for");
        leave_models();
        assert!(!picking());
        assert_eq!(keep_models(wanted, Ok(vec!["a".into()])), None);
        assert!(!picking(), "one that arrives after it was left isn't shown");

        let wanted = ask();
        assert_eq!(keep_models(wanted, Ok(vec!["a".into()])), Some(Ok(())));
        assert!(picking());
        leave_models();

        let wanted = ask();
        assert_eq!(keep_models(wanted, Err("No.".into())), Some(Err("No.".into())));
        assert!(!picking(), "without the list, it's the thread again");
        leave_models();
    }

    #[test]
    fn a_stream_is_read_however_it_is_cut() {
        let stream = "event: content_block_delta\r\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Caf\u{e9} \"}}\r\n\r\nevent: ping\ndata: {\"type\": \"ping\"}\n\ndata:{\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"au lait\"}}\n\n";
        let whole: Vec<String> = Events::default().feed(stream.as_bytes());
        assert_eq!(whole.len(), 3);
        // A byte at a time, which cuts the é in two, comes to the same.
        let mut events = Events::default();
        let pieces: Vec<String> = stream.as_bytes().iter().flat_map(|byte| events.feed(&[*byte])).collect();
        assert_eq!(pieces, whole);
        let mut text = String::new();
        for data in &whole {
            if let Step::Text(more) = step(Provider::Anthropic, data) {
                text.push_str(&more);
            }
        }
        assert_eq!(text, "Caf\u{e9} au lait");
        assert!(events.line.is_empty(), "nothing is left over after the last line");
    }

    #[test]
    fn each_provider_says_its_words_its_own_way() {
        let anthropic = |data: &str| step(Provider::Anthropic, data);
        assert_eq!(anthropic(r#"{"type":"message_start","message":{"id":"msg_1"}}"#), Step::Nothing);
        assert_eq!(anthropic(r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hm"}}"#), Step::Nothing, "thinking isn't the answer");
        assert_eq!(anthropic(r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Hi"}}"#), Step::Text("Hi".into()));
        assert_eq!(anthropic(r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":3}}"#), Step::Nothing);
        assert_eq!(anthropic(r#"{"type":"message_delta","delta":{"stop_reason":"refusal"}}"#), Step::Problem("The model declined to answer that.".into()));
        assert_eq!(anthropic(r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#), Step::Problem("Anthropic is busy right now. Ask again in a moment.".into()));
        assert_eq!(anthropic("not json"), Step::Nothing);

        let openai = |data: &str| step(Provider::OpenAi, data);
        assert_eq!(openai(r#"{"choices":[{"index":0,"delta":{"role":"assistant","content":""}}]}"#), Step::Nothing);
        assert_eq!(openai(r#"{"choices":[{"index":0,"delta":{"content":"Hi"}}]}"#), Step::Text("Hi".into()));
        assert_eq!(openai(r#"{"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}"#), Step::Nothing);
        assert_eq!(openai("[DONE]"), Step::Nothing);
        assert_eq!(step(Provider::OpenRouter, r#"{"error":{"code":502,"message":"Provider returned an error"}}"#), Step::Problem("Provider returned an error".into()));
    }

    #[test]
    fn a_saved_chat_is_shown_as_it_was_left() {
        let _alone = alone();
        let saved = r#"[{"question":"One?","answer":"1","model":"anthropic/claude-opus-5-5"},{"question":"Two?","answer":"","model":"anthropic/claude-opus-5-5","state":"waiting"}]"#;
        let Message::Items { items, .. } = preview(1, "", saved) else { panic!("expected items") };
        assert_eq!(items[0].id, "thread:wait");
        let shown = thread();
        assert_eq!((shown.turns.len(), shown.turns[1].state, shown.model.as_str()), (2, State::Waiting, "claude-opus-5-5"));
        let Message::Items { items, .. } = preview(1, "", r#"{"model":"gpt-5","turns":[]}"#) else { panic!("expected items") };
        assert_eq!(items[0].id, "thread:empty", "set up, with nothing asked yet");
        let Message::Items { items, .. } = preview(1, "", "") else { panic!("expected items") };
        assert_eq!(items[0].id, "key", "nothing saved shows how to set AI up");
        chat_of(&[]);
    }

    #[test]
    fn problems_say_what_to_do() {
        assert!(problem(Provider::Anthropic, 401, &Value::Null).contains("Forget Key"));
        assert_eq!(problem(Provider::OpenAi, 400, &json!({"error": {"message": "Bad model"}})), "Bad model");
        assert!(problem(Provider::OpenRouter, 429, &Value::Null).contains("slow down"));
        assert!(problem(Provider::Anthropic, 529, &Value::Null).contains("busy"));
    }

    /// Sends a made-up key to each provider over the real internet and checks each says no in
    /// words to act on. Costs nothing. Run by hand: `cargo test -p orbit-windows real_providers -- --ignored --nocapture`.
    #[test]
    #[ignore = "asks the providers online"]
    fn real_providers_refuse_a_wrong_key() {
        for provider in [Provider::Anthropic, Provider::OpenAi, Provider::OpenRouter] {
            let setup = Setup { provider, model: provider.default_model().unwrap_or("gpt-5").into() };
            let said = ask_provider(&setup, Some("sk-not-a-real-key"), &setup.model, &[], "Hi", &AtomicBool::new(false), &mut |_| true).unwrap_err();
            println!("{}: {said}", provider.name());
            assert!(said.contains("didn't accept the key") || said.contains("slow down"), "{said}");
        }
    }

    /// Asks a stand-in for Ollama on this PC that sends six words, one every 150 ms, and checks
    /// each is handed over as it's sent rather than all at the end. Run by hand, with the
    /// stand-in listening on 127.0.0.1:11434: `cargo test -p orbit-windows a_local_stream -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs a stand-in server on 127.0.0.1:11434"]
    fn a_local_stream_arrives_word_by_word() {
        let setup = Setup { provider: Provider::Ollama, model: "llama-test".into() };
        let started = Instant::now();
        let mut arrivals: Vec<(u128, String)> = Vec::new();
        ask_provider(&setup, None, &setup.model, &[], "Count to six", &AtomicBool::new(false), &mut |more| {
            arrivals.push((started.elapsed().as_millis(), more.to_string()));
            true
        })
        .expect("answered");
        println!("{arrivals:?}");
        assert_eq!(arrivals.iter().map(|(_, word)| word.as_str()).collect::<String>(), "One two three four five six.");
        let (first, last) = (arrivals[0].0, arrivals[arrivals.len() - 1].0);
        assert!(last - first >= 500, "the words came {} ms apart in all, so they weren't held back to the end", last - first);
        // And stopping partway reads no more.
        let mut taken = 0;
        ask_provider(&setup, None, &setup.model, &[], "Count to six", &AtomicBool::new(false), &mut |_| {
            taken += 1;
            taken < 2
        })
        .expect("stopped cleanly");
        assert_eq!(taken, 2);
        // And so does the flag Stop sets, before a word of it is handed over.
        let mut handed = 0;
        ask_provider(&setup, None, &setup.model, &[], "Count to six", &AtomicBool::new(true), &mut |_| {
            handed += 1;
            true
        })
        .expect("stopped cleanly");
        assert_eq!(handed, 0);
    }

    #[test]
    fn fallbacks_only_for_models_that_take_them() {
        assert!(takes_fallbacks("claude-opus-5-5"));
        assert!(!takes_fallbacks("claude-haiku-5-5"));
    }
}
