//! AI, with the user's own key: questions typed in the launcher go to the provider they chose
//! (Anthropic, OpenAI or OpenRouter with a key, or Ollama on this PC with none) and the answer is
//! shown beside the list.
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
use std::sync::{Mutex, OnceLock};

/// Where `ai.json` and `ai-key.bin` are kept: Orbit's data folder.
static DIR: OnceLock<PathBuf> = OnceLock::new();
/// This chat, oldest first.
static CHAT: Mutex<Vec<Turn>> = Mutex::new(Vec::new());
/// The most of the chat that's sent with a new question, and kept.
const CONTEXT_TURNS: usize = 12;
const KEPT_TURNS: usize = 40;
/// How long a model may take to start answering.
const ANSWER_WAIT_MS: u32 = 180_000;
const MOST_BYTES: usize = 8 * 1024 * 1024;

const SYSTEM: &str = "You are answering a question typed into Orbit, a keyboard launcher on Windows. \
Answer directly and briefly, as plain text: the answer is shown as plain text in a narrow panel, so \
use short paragraphs and simple lists, and no tables or headings. Use code blocks only for code.";

pub fn set_dir(dir: &Path) {
    let _ = DIR.set(dir.to_path_buf());
}

fn dir() -> Option<&'static Path> {
    DIR.get().map(PathBuf::as_path)
}

struct Turn {
    question: String,
    answer: String,
    model: String,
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

fn write_setup(setup: &Setup) -> Result<(), String> {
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
    let path = key_path().ok_or("Orbit has no data folder.")?;
    let sealed = protect(key.as_bytes(), true).ok_or("Windows couldn't encrypt the key.")?;
    crate::util::write_atomic(&path, &sealed).map_err(|_| "Couldn't save the key.".to_string())
}

/// Forgets the key, the provider and the chat.
pub fn forget() {
    if let Some(path) = key_path() {
        let _ = std::fs::remove_file(path);
    }
    if let Some(dir) = dir() {
        let _ = std::fs::remove_file(dir.join("ai.json"));
    }
    if let Ok(mut chat) = CHAT.lock() {
        chat.clear();
    }
}

/// What Settings says about AI.
pub fn status() -> String {
    match read_setup() {
        Some(setup) if setup.provider == Provider::Ollama => format!("Using Ollama on this PC{}.", model_words(&setup.model)),
        Some(setup) if read_key().is_some() => format!("Using {}{}, with your key.", setup.provider.name(), model_words(&setup.model)),
        _ => "Not set up. Type ai and a space in the launcher to choose a provider.".into(),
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
    write_key(&key)?;
    let model = provider.default_model().unwrap_or("").to_string();
    write_setup(&Setup { provider, model })?;
    Ok(format!("Your {} key is saved, encrypted for your Windows account. Ask away.", provider.name()))
}

pub fn use_ollama() -> Result<String, String> {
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
    match status {
        401 | 403 => format!("{} didn't accept the key. Choose Forget Key, then add a new one.", provider.name()),
        404 if said.is_empty() => "That model isn't there. Choose another with Change Model.".into(),
        429 => format!("{} says to slow down, or the account is out of credit.", provider.name()),
        _ if !said.is_empty() => said.chars().take(240).collect(),
        _ => format!("{} answered {status}.", provider.name()),
    }
}

fn send(provider: Provider, key: Option<&str>, path: &str, body: Option<&Value>) -> Result<Value, String> {
    let url = format!("{}{path}", provider.base());
    let body = body.map(Value::to_string);
    let method = if body.is_some() { "POST" } else { "GET" };
    let answer = http::request(method, &url, &auth_headers(provider, key), body.as_deref().map(str::as_bytes), ANSWER_WAIT_MS, MOST_BYTES).map_err(|why| match (why, provider) {
        (http::Failure::Unreachable, Provider::Ollama) => "Ollama isn't running on this PC. Start it, then try again.".to_string(),
        (http::Failure::Unreachable, _) => format!("Couldn't reach {}. Check your connection.", provider.name()),
        (http::Failure::TooBig, _) => "The answer was too long to show.".to_string(),
        (http::Failure::BadAddress, _) => "That provider's address is wrong.".to_string(),
    })?;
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
    let mut ids: Vec<String> = answer.get("data").and_then(Value::as_array).into_iter().flatten().filter_map(|model| model.get("id").and_then(Value::as_str)).map(str::to_string).collect();
    if provider == Provider::OpenAi {
        ids.retain(|id| openai_chat_model(id));
        ids.sort_by(|a, b| b.cmp(a));
    }
    Ok(ids)
}

/// OpenAI lists every model it has. These answer chat.
fn openai_chat_model(id: &str) -> bool {
    let chat = id.starts_with("gpt-") || id.starts_with("chatgpt-") || (id.starts_with('o') && id.chars().nth(1).is_some_and(|c| c.is_ascii_digit()));
    let not = ["audio", "realtime", "transcribe", "tts", "image", "search", "embedding", "instruct", "codex", "pro", "deep-research", "computer"];
    // Dated copies, such as gpt-5-2025-08-07, are left out: the plain name is the same model.
    let dated = id.rsplit('-').take(3).all(|part| part.chars().all(|c| c.is_ascii_digit())) && id.matches('-').count() >= 3;
    chat && !not.iter().any(|word| id.contains(word)) && !dated
}

/// The model to ask: the one chosen, or else the provider's first.
fn model_for(setup: &Setup, key: Option<&str>) -> Result<String, String> {
    if !setup.model.is_empty() {
        return Ok(setup.model.clone());
    }
    let first = models(setup.provider, key)?.into_iter().next().ok_or_else(|| match setup.provider {
        Provider::Ollama => "Ollama has no models yet. Run ollama pull with one, such as llama3.2.".to_string(),
        provider => format!("{} lists no models for this key.", provider.name()),
    })?;
    let _ = write_setup(&Setup { provider: setup.provider, model: first.clone() });
    Ok(first)
}

/// Models that take Anthropic's server-side fallback when a safety check declines a request.
fn takes_fallbacks(model: &str) -> bool {
    ["claude-fable-5-2", "claude-fable-5-1", "claude-opus-5-5", "claude-opus-5", "claude-sonnet-5-5"].contains(&model)
}

fn ask_provider(setup: &Setup, key: Option<&str>, model: &str, history: &[(String, String)], question: &str) -> Result<String, String> {
    let mut messages = Vec::new();
    for (asked, answered) in history {
        messages.push(json!({ "role": "user", "content": asked }));
        messages.push(json!({ "role": "assistant", "content": answered }));
    }
    messages.push(json!({ "role": "user", "content": question }));
    if setup.provider == Provider::Anthropic {
        let mut body = json!({ "model": model, "max_tokens": 16000, "system": SYSTEM, "messages": messages });
        let mut headers_extra = false;
        if takes_fallbacks(model) {
            body["fallbacks"] = json!("default");
            headers_extra = true;
        }
        let answer = if headers_extra {
            let url = format!("{}/messages", Provider::Anthropic.base());
            let mut headers = auth_headers(Provider::Anthropic, key);
            headers.push("anthropic-beta: server-side-fallback-2026-07-01".into());
            let text = body.to_string();
            let got = http::request("POST", &url, &headers, Some(text.as_bytes()), ANSWER_WAIT_MS, MOST_BYTES).map_err(|_| "Couldn't reach Anthropic. Check your connection.".to_string())?;
            let value: Value = serde_json::from_slice(&got.body).unwrap_or(Value::Null);
            if got.status != 200 {
                return Err(problem(Provider::Anthropic, got.status, &value));
            }
            value
        } else {
            send(Provider::Anthropic, key, "/messages", Some(&body))?
        };
        if answer.get("stop_reason").and_then(Value::as_str) == Some("refusal") {
            return Err("The model declined to answer that.".into());
        }
        let text: String = answer.get("content").and_then(Value::as_array).into_iter().flatten().filter(|block| block.get("type").and_then(Value::as_str) == Some("text")).filter_map(|block| block.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("");
        return if text.trim().is_empty() { Err("The model gave no answer.".into()) } else { Ok(text.trim().to_string()) };
    }
    messages.insert(0, json!({ "role": "system", "content": SYSTEM }));
    let body = json!({ "model": model, "messages": messages });
    let answer = send(setup.provider, key, "/chat/completions", Some(&body))?;
    let text = answer.pointer("/choices/0/message/content").and_then(Value::as_str).unwrap_or("").trim().to_string();
    if text.is_empty() { Err("The model gave no answer.".into()) } else { Ok(text) }
}

// --- The list ----------------------------------------------------------------------------------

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

fn chat_items(model: &str, query: &str) -> Vec<Item> {
    let chat = CHAT.lock().map(|chat| chat.iter().map(|turn| (turn.question.clone(), turn.answer.clone(), turn.model.clone())).collect::<Vec<_>>()).unwrap_or_default();
    let question = query.trim();
    let mut items = Vec::new();
    let answered = chat.last().is_some_and(|(asked, _, _)| asked == question);
    if !question.is_empty() && !answered {
        items.push(Item {
            id: "ask".into(),
            title: question.chars().take(200).collect(),
            subtitle: if chat.is_empty() { format!("Ask {}", short_model(model)) } else { format!("Ask {}, following on from this chat", short_model(model)) },
            actions: vec![callback("Ask", "ask", "play"), callback("Ask in a New Chat", "ask-new", "add")],
            ..Item::default()
        });
    }
    for (index, (asked, answer, model)) in chat.iter().enumerate().rev() {
        let first_line = answer.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("");
        items.push(Item {
            id: format!("turn-{index}"),
            title: asked.chars().take(200).collect(),
            subtitle: first_line.chars().take(200).collect(),
            accessory: short_model(model),
            section: "This chat".into(),
            actions: vec![
                ItemAction { title: "Copy Answer".into(), kind: ActionKind::Copy(answer.clone()), shortcut: None, icon: Some("copy".into()) },
                ItemAction { title: "Paste Answer".into(), kind: ActionKind::Paste(answer.clone()), shortcut: None, icon: Some("paste".into()) },
                callback("New Chat", "new", "refresh"),
                callback("Change Model", "models", "settings"),
            ],
            detail: answer.clone(),
            ..Item::default()
        });
    }
    if question.is_empty() {
        if chat.is_empty() {
            items.push(Item { id: "hint".into(), title: "Type a question, then press Enter".into(), subtitle: format!("Asks {}", short_model(model)), ..Item::default() });
        }
        items.push(Item { id: "models".into(), title: "Change Model".into(), subtitle: format!("Now {}", if model.is_empty() { "the provider's first" } else { model }), section: "AI".into(), actions: vec![callback("Change Model", "models", "settings")], ..Item::default() });
        if !chat.is_empty() {
            items.push(Item { id: "new".into(), title: "New Chat".into(), subtitle: "Start again without this chat".into(), section: "AI".into(), actions: vec![callback("New Chat", "new", "refresh")], ..Item::default() });
        }
        items.push(Item { id: "forget".into(), title: "Forget Key".into(), subtitle: "Remove the key and choose a provider again".into(), section: "AI".into(), actions: vec![callback("Forget Key", "forget", "trash")], ..Item::default() });
    }
    items
}

/// "claude-opus-5-5" stays; "anthropic/claude-x" loses its maker.
fn short_model(model: &str) -> String {
    if model.is_empty() { "the model".into() } else { model.rsplit('/').next().unwrap_or(model).to_string() }
}

/// The list for what's typed. Answers at once: nothing is asked until Enter.
pub fn search(id: u64, query: &str) -> Message {
    let items = match read_setup() {
        Some(setup) if setup.provider == Provider::Ollama || read_key().is_some() => chat_items(&setup.model, query),
        _ => setup_items(),
    };
    Message::Items { id, items, empty: Some("Type a question".into()), filters: Vec::new() }
}

/// An item's callback, on a thread of its own: asking can take a while.
pub fn action(action: &str, id: u64, query: &str, post: impl FnOnce(Message) + Send + 'static) {
    let (action, query) = (action.to_string(), query.trim().to_string());
    let _ = std::thread::Builder::new().name("orbit-ai".into()).spawn(move || {
        let said = match action.as_str() {
            "ask" | "ask-new" => {
                if action == "ask-new" {
                    if let Ok(mut chat) = CHAT.lock() {
                        chat.clear();
                    }
                }
                ask(&query).map(|_| search(id, &query))
            }
            "new" => {
                if let Ok(mut chat) = CHAT.lock() {
                    chat.clear();
                }
                Ok(search(id, ""))
            }
            "forget" => {
                forget();
                Ok(search(id, ""))
            }
            "models" => model_items(id),
            "ollama" => use_ollama().map(|said| Message::Done { id, message: Some(said), close: false }),
            other => match other.strip_prefix("model:") {
                Some(model) => match read_setup() {
                    Some(setup) => write_setup(&Setup { provider: setup.provider, model: model.to_string() }).map(|_| search(id, "")),
                    None => Err("Set up AI first.".into()),
                },
                None => Err("AI can't do that.".into()),
            },
        };
        post(said.unwrap_or_else(|message| Message::Error { id, message }));
    });
}

/// What a hidden preview shows: the turns in `saved` (`[{"question", "answer", "model"}]`) as
/// this chat, under `model`'s name, or the setup rows when there are none. Nothing is asked.
pub fn preview(id: u64, query: &str, saved: &str) -> Message {
    let turns: Vec<Value> = serde_json::from_str(saved).unwrap_or_default();
    if turns.is_empty() {
        return Message::Items { id, items: setup_items(), empty: None, filters: Vec::new() };
    }
    let model = turns.last().map(|turn| str_of(turn, "model")).unwrap_or_default();
    if let Ok(mut chat) = CHAT.lock() {
        *chat = turns.iter().map(|turn| Turn { question: str_of(turn, "question"), answer: str_of(turn, "answer"), model: str_of(turn, "model") }).collect();
    }
    Message::Items { id, items: chat_items(&model, query), empty: None, filters: Vec::new() }
}

fn str_of(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn ask(question: &str) -> Result<(), String> {
    if question.is_empty() {
        return Err("Type a question first.".into());
    }
    let setup = read_setup().ok_or("Set up AI first.")?;
    let key = read_key();
    if setup.provider != Provider::Ollama && key.is_none() {
        return Err("Your key is gone. Copy it again and choose Use the API key you copied.".into());
    }
    let model = model_for(&setup, key.as_deref())?;
    let history: Vec<(String, String)> = CHAT.lock().map(|chat| chat.iter().rev().take(CONTEXT_TURNS).rev().map(|turn| (turn.question.clone(), turn.answer.clone())).collect()).unwrap_or_default();
    let answer = ask_provider(&setup, key.as_deref(), &model, &history, question)?;
    if let Ok(mut chat) = CHAT.lock() {
        chat.push(Turn { question: question.to_string(), answer, model });
        let extra = chat.len().saturating_sub(KEPT_TURNS);
        chat.drain(..extra);
    }
    Ok(())
}

fn model_items(id: u64) -> Result<Message, String> {
    let setup = read_setup().ok_or("Set up AI first.")?;
    let key = read_key();
    let mut ids = models(setup.provider, key.as_deref())?;
    if setup.provider == Provider::OpenRouter && !ids.iter().any(|id| id == "openrouter/auto") {
        ids.insert(0, "openrouter/auto".into());
    }
    let items = ids
        .into_iter()
        .take(orbit_core::extension::MAX_ITEMS)
        .map(|model| Item {
            id: format!("model-{model}"),
            accessory: if model == setup.model { "In use".into() } else { String::new() },
            actions: vec![callback("Use This Model", &format!("model:{model}"), "check")],
            title: model,
            section: format!("{} models", setup.provider.name()),
            ..Item::default()
        })
        .collect();
    Ok(Message::Items { id, items, empty: Some("No models".into()), filters: Vec::new() })
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn a_question_asks_and_an_answer_shows_beside_the_list() {
        if let Ok(mut chat) = CHAT.lock() {
            chat.clear();
            chat.push(Turn { question: "What is 2+2?".into(), answer: "4".into(), model: "claude-opus-5-5".into() });
        }
        let items = chat_items("claude-opus-5-5", "What is 2+2?");
        assert_eq!(items[0].id, "turn-0", "the question just answered shows its answer, not Ask");
        assert_eq!(items[0].detail, "4");
        let items = chat_items("claude-opus-5-5", "And 3+3?");
        assert_eq!(items[0].id, "ask");
        assert!(items[0].subtitle.contains("following on"));
        if let Ok(mut chat) = CHAT.lock() {
            chat.clear();
        }
    }

    #[test]
    fn problems_say_what_to_do() {
        assert!(problem(Provider::Anthropic, 401, &Value::Null).contains("Forget Key"));
        assert_eq!(problem(Provider::OpenAi, 400, &json!({"error": {"message": "Bad model"}})), "Bad model");
        assert!(problem(Provider::OpenRouter, 429, &Value::Null).contains("slow down"));
    }

    /// Sends a made-up key to each provider over the real internet and checks each says no in
    /// words to act on. Costs nothing. Run by hand: `cargo test -p orbit-windows real_providers -- --ignored --nocapture`.
    #[test]
    #[ignore = "asks the providers online"]
    fn real_providers_refuse_a_wrong_key() {
        for provider in [Provider::Anthropic, Provider::OpenAi, Provider::OpenRouter] {
            let setup = Setup { provider, model: provider.default_model().unwrap_or("gpt-5").into() };
            let said = ask_provider(&setup, Some("sk-not-a-real-key"), &setup.model, &[], "Hi").unwrap_err();
            println!("{}: {said}", provider.name());
            assert!(said.contains("didn't accept the key") || said.contains("slow down"), "{said}");
        }
    }

    #[test]
    fn fallbacks_only_for_models_that_take_them() {
        assert!(takes_fallbacks("claude-opus-5-5"));
        assert!(!takes_fallbacks("claude-haiku-5-5"));
    }
}
