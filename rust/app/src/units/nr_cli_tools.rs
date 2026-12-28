//! Setup of Claude Code, Codex and Hermes from the dashboard: src/app/api/cli-tools/{claude-settings,
//! codex-settings,codex-profiles,hermes-settings,hermes-profiles,all-statuses}/route.js.
//! Standalone only, behind the dashboard login. Proof: rust/testkit/cli-tools-diff.mjs.
//!
//! These routes edit the user's own files, so they are stricter than the original: a file that
//! cannot be read is refused instead of replaced, a file is replaced in one step and keeps its
//! permissions, comments in Codex' config survive, and Reset takes a key out of Codex' `auth.json`
//! only when it is a key of this server.
use std::cmp::Ordering;
use std::fs;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use axum::extract::{Query, Request};
use axum::http::Uri;
use axum::response::Response;
use nr_db::js;
use regex::Regex;
use serde_json::{Map, Value, json};
use toml_edit::{DocumentMut, InlineTable, Item, Table, TableLike, value};

use super::nr_chat_handler::uuid_v4;
use super::nr_hermes_yaml as yaml;
use super::nr_manage::{Answer, Refusal, bad, call, finish, missing, object, serve};
use crate::db::Database;

const PROVIDER: &str = "9router";
const COMPACT_HEADER: &str = "x-9router-compact-model";
const COMPACT_RESTORE: &str = "_9routerCompactRestore";
const HEADERS: &str = "ANTHROPIC_CUSTOM_HEADERS";
const HINTS: &str = "CLAUDE_CODE_GATEWAY_HINT_HEADERS";
const PRECOMPUTE: &str = "precomputeCompactionEnabled";
const WINDOW: &str = "CLAUDE_CODE_AUTO_COMPACT_WINDOW";
const EXA_URL: &str = "https://mcp.exa.ai/mcp";
/// What the status page asks about, in its order; null for a tool this server cannot set up.
const TOOLS: [&str; 19] = [
    "claude",
    "codex",
    "opencode",
    "droid",
    "openclaw",
    "hermes",
    "cowork",
    "cline",
    "kilo",
    "deepseek-tui",
    "jcode",
    "grok-build",
    "devin",
    "pi",
    "omp",
    "crush",
    "forge",
    "smelt",
    "codewhale",
];
/// One edit at a time: each reads a file and writes it back.
static EDITING: Mutex<()> = Mutex::new(());

fn home() -> Result<PathBuf, Refusal> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    let home = home.filter(|home| !home.is_empty()).map(PathBuf::from);
    home.ok_or(Refusal::Failed)
}

fn broken(path: &Path, error: &std::io::Error) -> Refusal {
    eprintln!("[API] {}: {error}", path.display());
    Refusal::Failed
}

/// The text of a file, `None` when there is none.
fn read(path: &Path) -> Result<Option<String>, Refusal> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(broken(path, &error)),
    }
}

/// Replaces a file in one step. It keeps its permissions; a new one is private, as it holds a key.
pub(super) fn write(path: &Path, text: &str) -> Result<(), Refusal> {
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let folder = path.parent().ok_or(Refusal::Failed)?;
    let draft = folder.join(format!(".9router-{}", uuid_v4()));
    let save = || {
        fs::create_dir_all(folder)?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&draft)?;
        file.write_all(text.as_bytes())?;
        if let Ok(old) = fs::metadata(&path) {
            file.set_permissions(old.permissions())?;
        }
        file.sync_all()?;
        fs::rename(&draft, &path)
    };
    save().map_err(|error| {
        let _ = fs::remove_file(&draft);
        broken(&path, &error)
    })
}

fn pretty(value: &Value) -> Result<String, Refusal> {
    serde_json::to_string_pretty(value).map_err(|_| Refusal::Failed)
}

/// `which name`
fn on_path(name: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|folder| {
        let names = [
            name.to_owned(),
            format!("{name}.cmd"),
            format!("{name}.exe"),
        ];
        let names = &names[..if cfg!(windows) { 3 } else { 1 }];
        names.iter().any(|name| is_program(&folder.join(name)))
    })
}

pub(super) fn is_program(path: &Path) -> bool {
    let Ok(data) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    let runs = std::os::unix::fs::PermissionsExt::mode(&data.permissions()) & 0o111 != 0;
    #[cfg(not(unix))]
    let runs = true;
    data.is_file() && runs
}

fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value[name].as_str().unwrap_or_default()
}

/// Text that can stand between double quotes in YAML and TOML, or on a line of its own.
fn plain<'a>(value: &'a str, name: &str) -> Result<&'a str, Refusal> {
    if value.contains(['"', '\\']) || value.chars().any(char::is_control) {
        return Err(bad(format!("{name} has a character that is not allowed")));
    }
    Ok(value)
}

fn with_v1(url: &str) -> String {
    let end = if url.ends_with("/v1") { "" } else { "/v1" };
    format!("{url}{end}")
}

/// `localeCompare` for names of letters, digits, `_` and `-`.
fn by_name(a: &str, b: &str) -> Ordering {
    let key = |name: &str| {
        let rank = |c: char| match c {
            '_' => '\u{1}',
            '-' => '\u{2}',
            other => other.to_ascii_lowercase(),
        };
        name.chars().map(rank).collect::<String>()
    };
    key(a).cmp(&key(b)).then_with(|| b.cmp(a))
}

// ---- Claude Code

/// `JSON.parse` that accepts a comma before a closing bracket; null when it is not JSON.
fn lenient_json(text: &str) -> Value {
    let commas = Regex::new(r",(\s*[}\]])").expect("a constant pattern");
    js::parse(&commas.replace_all(text, "$1")).unwrap_or_default()
}

/// A JSON object to edit; what is not one is refused, so nothing in it is lost.
fn json_object(path: &Path, text: &str) -> Result<Value, Refusal> {
    let data = js::parse(text).filter(Value::is_object);
    data.ok_or_else(|| {
        let message = format!("{} is not valid JSON. Correct it first.", path.display());
        Refusal::Status(409, message)
    })
}

/// `readCompactHeaders`: the model for compaction and the other header lines.
fn compact_headers(env: &Value) -> (String, String) {
    let (mut model, mut other) = (String::new(), Vec::new());
    if let Some(lines) = env[HEADERS].as_str() {
        for line in lines
            .split('\n')
            .map(|line| line.strip_suffix('\r').unwrap_or(line))
        {
            match line.split_once(':') {
                Some((name, value)) if js::trim(name).to_lowercase() == COMPACT_HEADER => {
                    model = js::trim(value).to_owned();
                }
                _ => other.push(line),
            }
        }
    }
    (model, other.join("\n"))
}

/// `isValidClaudeCompactModel`
fn is_compact_model(model: &str) -> bool {
    let name = js::trim(model);
    let marked =
        name.len() >= 4 && name.is_ascii() && name[name.len() - 4..].eq_ignore_ascii_case("[1m]");
    let name = if marked {
        &name[..name.len() - 4]
    } else {
        name
    };
    let printable = model.bytes().all(|byte| (0x20..=0x7e).contains(&byte));
    model.len() <= 512 && printable && !model.contains(',') && !js::trim(name).is_empty()
}

/// `setCompactModel`: what it replaces is kept beside it, for Reset.
fn set_compact(settings: &mut Value, model: &str) {
    let (current, other) = compact_headers(&settings["env"]);
    let saved = settings
        .get(COMPACT_RESTORE)
        .filter(|saved| js::truthy(saved))
        .cloned();
    if !model.is_empty() {
        let restore = saved.unwrap_or_else(|| {
            let old = [
                ("hints", settings["env"].get(HINTS)),
                ("precompute", settings.get(PRECOMPUTE)),
            ];
            let old = old
                .into_iter()
                .filter_map(|(name, old)| Some((name.to_owned(), old?.clone())));
            Value::Object(old.collect())
        });
        let line = format!("{COMPACT_HEADER}: {model}");
        let lines = if other.is_empty() {
            line
        } else {
            format!("{other}\n{line}")
        };
        settings["env"][HINTS] = json!("1");
        settings["env"][HEADERS] = json!(lines);
        settings[COMPACT_RESTORE] = restore;
        settings[PRECOMPUTE] = json!(false);
        return;
    }
    if current.is_empty() && saved.is_none() {
        return;
    }
    if other.is_empty() {
        js::delete(&mut settings["env"], HEADERS);
    } else {
        settings["env"][HEADERS] = json!(other);
    }
    let Some(saved) = saved else {
        return;
    };
    if settings["env"][HINTS] == "1" {
        if saved["hints"].is_string() {
            settings["env"][HINTS] = saved["hints"].clone();
        } else {
            js::delete(&mut settings["env"], HINTS);
        }
    }
    if settings[PRECOMPUTE] == false {
        if saved["precompute"].is_boolean() {
            settings[PRECOMPUTE] = saved["precompute"].clone();
        } else {
            js::delete(settings, PRECOMPUTE);
        }
    }
    js::delete(settings, COMPACT_RESTORE);
}

/// Adds or removes the Exa search server in `~/.claude.json`; the new text when it changes.
fn exa_edit(path: &Path, enabled: bool) -> Result<Option<String>, Refusal> {
    let old = read(path)?
        .map(|text| json_object(path, &text))
        .transpose()?;
    let old = old.unwrap_or_else(|| json!({}));
    let mut data = old.clone();
    let servers = &old["mcpServers"];
    if enabled {
        let mut servers = servers.as_object().cloned().unwrap_or_default();
        servers.insert("exa".into(), json!({"type": "http", "url": EXA_URL}));
        data["mcpServers"] = Value::Object(servers);
    } else if let Some(servers) = data.get_mut("mcpServers").and_then(Value::as_object_mut) {
        servers.shift_remove("exa");
        if servers.is_empty() {
            js::delete(&mut data, "mcpServers");
        }
    }
    if data == old {
        Ok(None)
    } else {
        pretty(&data).map(Some)
    }
}

fn claude_status() -> Answer {
    let home = home()?;
    let path = home.join(".claude/settings.json");
    if !on_path("claude") && !path.exists() {
        let message = "Claude CLI is not installed";
        return Ok((
            200,
            json!({"installed": false, "settings": null, "message": message}),
        ));
    }
    let settings = read(&path)
        .ok()
        .flatten()
        .map_or(Value::Null, |text| lenient_json(&text));
    let own = read(&home.join(".claude.json")).ok().flatten();
    let own = own.map_or(Value::Null, |text| lenient_json(&text));
    let answer = json!({
        "installed": true, "settings": settings,
        "compactModel": compact_headers(&settings["env"]).0,
        "has9Router": js::truthy(&settings["env"]["ANTHROPIC_BASE_URL"]),
        "exaMcpEnabled": js::truthy(&own["mcpServers"]["exa"]), "settingsPath": path,
    });
    Ok((200, answer))
}

fn claude_apply(body: &[u8]) -> Answer {
    let body = object(body)?;
    let env = body["env"]
        .as_object()
        .ok_or_else(|| bad("Invalid env object"))?;
    let mut env = env.clone();
    let compact = body.get("compactModel");
    let compact = compact.map(|model| model.as_str().ok_or_else(|| bad("Invalid compact model")));
    let compact = compact.transpose()?;
    if compact.is_some_and(|model| !model.is_empty() && !is_compact_model(model)) {
        return Err(bad("Invalid compact model"));
    }
    if let Some(url) = env
        .get_mut("ANTHROPIC_BASE_URL")
        .filter(|url| js::truthy(url))
    {
        *url = json!(with_v1(
            url.as_str().ok_or_else(|| bad("Invalid env object"))?
        ));
    }
    let home = home()?;
    let path = home.join(".claude/settings.json");
    let settings = read(&path)?
        .map(|text| json_object(&path, &text))
        .transpose()?;
    let mut settings = settings.unwrap_or_else(|| json!({}));
    // A token that is there stays; Reset takes it out.
    if js::truthy(&settings["env"]["ANTHROPIC_AUTH_TOKEN"]) {
        env.shift_remove("ANTHROPIC_AUTH_TOKEN");
    }
    let mut merged = settings["env"].as_object().cloned().unwrap_or_default();
    merged.extend(env);
    if js::truthy(&body["autoCompactWindow"]) {
        merged.insert(
            WINDOW.into(),
            json!(js::to_string(&body["autoCompactWindow"])),
        );
    } else {
        merged.shift_remove(WINDOW);
    }
    settings["hasCompletedOnboarding"] = json!(true);
    settings["env"] = Value::Object(merged);
    if let Some(model) = compact {
        set_compact(&mut settings, js::trim(model));
    }
    let own = home.join(".claude.json");
    let exa = exa_edit(&own, js::truthy(&body["exaMcpEnabled"]))?;
    write(&path, &pretty(&settings)?)?;
    if let Some(exa) = exa {
        write(&own, &exa)?;
    }
    Ok((
        200,
        json!({"success": true, "message": "Settings updated successfully"}),
    ))
}

fn claude_reset() -> Answer {
    let home = home()?;
    let path = home.join(".claude/settings.json");
    let Some(old) = read(&path)? else {
        return Ok((
            200,
            json!({"success": true, "message": "No settings file to reset"}),
        ));
    };
    let mut settings = json_object(&path, &old)?;
    if settings["env"].is_object() {
        set_compact(&mut settings, "");
        for name in [
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_DEFAULT_OPUS_MODEL",
            "ANTHROPIC_DEFAULT_SONNET_MODEL",
            "ANTHROPIC_DEFAULT_HAIKU_MODEL",
            "API_TIMEOUT_MS",
            WINDOW,
        ] {
            js::delete(&mut settings["env"], name);
        }
        if settings["env"] == json!({}) {
            js::delete(&mut settings, "env");
        }
    }
    let own = home.join(".claude.json");
    if let Some(exa) = exa_edit(&own, false)? {
        write(&own, &exa)?;
    }
    write(&path, &pretty(&settings)?)?;
    Ok((
        200,
        json!({"success": true, "message": "Settings reset successfully"}),
    ))
}

// ---- Codex

fn codex_status() -> Answer {
    let path = home()?.join(".codex/config.toml");
    if !on_path("codex") && !path.exists() {
        let message = "Codex CLI is not installed";
        return Ok((
            200,
            json!({"installed": false, "config": null, "message": message}),
        ));
    }
    let config = read(&path)?;
    let marks = ["model_provider = \"9router\"", "[model_providers.9router]"];
    let ours = config
        .as_ref()
        .is_some_and(|text| marks.iter().any(|mark| text.contains(mark)));
    let answer = json!({
        "installed": true, "config": config, "has9Router": ours, "configPath": path,
    });
    Ok((200, answer))
}

fn codex_config(path: &Path, text: &str) -> Result<DocumentMut, Refusal> {
    text.parse().map_err(|_| {
        let message = format!("{} is not valid TOML. Correct it first.", path.display());
        Refusal::Status(409, message)
    })
}

/// The table `name`, made when it is missing.
fn table<'a>(config: &'a mut DocumentMut, name: &str) -> Result<&'a mut dyn TableLike, Refusal> {
    let item = config.entry(name).or_insert(Item::None);
    if !item.is_table_like() {
        let mut new = Table::new();
        new.set_implicit(true);
        *item = Item::Table(new);
    }
    item.as_table_like_mut().ok_or(Refusal::Failed)
}

fn codex_apply(body: &[u8]) -> Answer {
    let body = object(body)?;
    let [url, key, model] = ["baseUrl", "apiKey", "model"].map(|name| text(&body, name));
    if url.is_empty() || key.is_empty() || model.is_empty() {
        return Err(bad("baseUrl, apiKey and model are required"));
    }
    let helper = Some(text(&body, "subagentModel")).filter(|model| !model.is_empty());
    let helper = plain(helper.unwrap_or(model), "subagentModel")?;
    let (url, key, model) = (
        plain(url, "baseUrl")?,
        plain(key, "apiKey")?,
        plain(model, "model")?,
    );
    let path = home()?.join(".codex/config.toml");
    let mut config = codex_config(&path, &read(&path)?.unwrap_or_default())?;
    config["model"] = value(model);
    config["model_provider"] = value(PROVIDER);
    let mut headers = InlineTable::new();
    headers.insert("Authorization", format!("Bearer {key}").into());
    let mut own = Table::new();
    own["name"] = value("9Router");
    own["base_url"] = value(with_v1(url));
    own["wire_api"] = value("responses");
    own["http_headers"] = value(headers);
    table(&mut config, "model_providers")?.insert(PROVIDER, Item::Table(own));
    let agents = table(&mut config, "agents")?;
    agents.remove("subagent");
    agents.insert("default_subagent_model", value(helper));
    write(&path, &config.to_string())?;
    let message = "Codex settings applied successfully!";
    Ok((
        200,
        json!({"success": true, "message": message, "configPath": path}),
    ))
}

fn codex_reset(database: &Database) -> Answer {
    let folder = home()?.join(".codex");
    let path = folder.join("config.toml");
    let Some(old) = read(&path)? else {
        return Ok((
            200,
            json!({"success": true, "message": "No config file to reset"}),
        ));
    };
    let mut config = codex_config(&path, &old)?;
    if config.get("model_provider").and_then(Item::as_str) == Some(PROVIDER) {
        config.remove("model");
        config.remove("model_provider");
    }
    for (name, entries) in [
        ("model_providers", &[PROVIDER][..]),
        ("agents", &["default_subagent_model", "subagent"][..]),
    ] {
        if let Some(table) = config.get_mut(name).and_then(Item::as_table_like_mut) {
            for entry in entries {
                table.remove(entry);
            }
        }
    }
    write(&path, &config.to_string())?;

    // An early version saved the key of this server there. The user's own key and login stay.
    let login = folder.join("auth.json");
    let saved = read(&login)?
        .and_then(|text| js::parse(&text))
        .unwrap_or_default();
    let key = &saved["OPENAI_API_KEY"];
    let keys = call(database, "getApiKeys", &[])?;
    let mut keys = keys.as_array().into_iter().flatten();
    if key == "sk_9router" || key.is_string() && keys.any(|row| row["key"] == *key) {
        let mut saved = saved.clone();
        js::delete(&mut saved, "OPENAI_API_KEY");
        js::delete(&mut saved, "auth_mode");
        if saved == json!({}) {
            fs::remove_file(&login).map_err(|error| broken(&login, &error))?;
        } else {
            write(&login, &pretty(&saved)?)?;
        }
    }
    Ok((
        200,
        json!({"success": true, "message": "Rouster9 settings removed successfully"}),
    ))
}

const PROFILE_END: &str = ".config.toml";

fn is_name(name: &str) -> bool {
    let allowed = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_';
    (1..=64).contains(&name.len()) && name.bytes().all(allowed)
}

fn codex_profile_name(body: &Value) -> Option<String> {
    let name = js::trim(text(body, "name")).to_lowercase();
    (is_name(&name) && name != "config").then_some(name)
}

fn codex_profiles() -> Answer {
    let folder = home()?.join(".codex");
    let model = Regex::new(r#"(?m)^\s*model\s*=\s*(?:"([^"\n]+)"|'([^"\n]+)')"#);
    let model = model.map_err(|_| Refusal::Failed)?;
    let mut names: Vec<String> = match fs::read_dir(&folder) {
        Ok(files) => {
            let files = files
                .flatten()
                .filter_map(|file| file.file_name().into_string().ok());
            files
                .filter_map(|file| Some(file.strip_suffix(PROFILE_END)?.to_owned()))
                .collect()
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(broken(&folder, &error)),
    };
    names.sort_by(|a, b| by_name(a, b));
    let rows = names.iter().map(|name| {
        let config = fs::read_to_string(folder.join(format!("{name}{PROFILE_END}")));
        let config = config.unwrap_or_default();
        let found = model.captures(&config);
        let found = found.and_then(|found| Some(found.get(1).or(found.get(2))?.as_str().to_owned()));
        json!({"name": name, "model": found.unwrap_or_default(), "command": format!("codex -p {name}")})
    });
    Ok((200, json!({"profiles": rows.collect::<Vec<_>>()})))
}

fn save_codex_profile(body: &[u8]) -> Answer {
    let body = object(body)?;
    let name = codex_profile_name(&body).ok_or_else(|| {
        bad("Profile name can only contain alphanumeric characters, dashes, underscores and cannot be 'config'")
    })?;
    let model = js::trim(text(&body, "model"));
    if model.is_empty() || model.encode_utf16().count() > 256 || plain(model, "model").is_err() {
        return Err(bad("Invalid model name"));
    }
    let command = format!("codex -p {name}");
    let config = format!("# {command}\nmodel = \"{model}\"\nmodel_provider = \"9router\"\n");
    write(
        &home()?.join(".codex").join(format!("{name}{PROFILE_END}")),
        &config,
    )?;
    let profile = json!({"name": name, "model": model, "command": command});
    Ok((200, json!({"success": true, "profile": profile})))
}

fn delete_codex_profile(body: &[u8]) -> Answer {
    let name = codex_profile_name(&object(body)?).ok_or_else(|| bad("Invalid profile name"))?;
    let path = home()?.join(".codex").join(format!("{name}{PROFILE_END}"));
    match fs::remove_file(&path) {
        Ok(()) => Ok((
            200,
            json!({"success": true, "message": format!("Profile {name} deleted")}),
        )),
        Err(error) if error.kind() == ErrorKind::NotFound => Err(missing("Profile not found")),
        Err(error) => Err(broken(&path, &error)),
    }
}

// ---- Hermes

/// A Hermes profile: `~/.hermes`, or a folder in `~/.hermes/profiles`.
struct Hermes {
    name: String,
    folder: PathBuf,
    default: bool,
}

impl Hermes {
    fn is_profile_name(name: &str) -> bool {
        let start = name.starts_with(|first: char| first.is_ascii_alphanumeric());
        start && is_name(name) && !name.eq_ignore_ascii_case("default")
    }

    /// `resolveHermesHome`
    fn at(name: &str) -> Result<Self, Refusal> {
        let (root, name) = (home()?.join(".hermes"), js::trim(name));
        if name.is_empty() || name == "default" {
            return Ok(Self {
                name: "default".into(),
                folder: root,
                default: true,
            });
        }
        if !Self::is_profile_name(name) {
            return Err(bad(
                "Invalid Hermes profile name (letters, digits, - and _ only, max 64 chars)",
            ));
        }
        Ok(Self {
            name: name.into(),
            folder: root.join("profiles").join(name),
            default: false,
        })
    }

    /// The same, for a profile that is there. Only Hermes makes profiles.
    fn existing(name: &str) -> Result<Self, Refusal> {
        let hermes = Self::at(name)?;
        if !hermes.default && !hermes.folder.is_dir() {
            return Err(missing(&format!(
                "Hermes profile \"{}\" not found",
                hermes.name
            )));
        }
        Ok(hermes)
    }

    fn config(&self) -> PathBuf {
        self.folder.join("config.yaml")
    }

    fn yaml(&self) -> Result<String, Refusal> {
        Ok(read(&self.config())?.unwrap_or_default())
    }

    /// Of `.env` only the key changes: it also holds the user's other secrets.
    fn save(&self, yaml: &str, key: &str) -> Result<(), Refusal> {
        write(&self.config(), yaml)?;
        if key.is_empty() {
            return Ok(());
        }
        let path = self.folder.join(".env");
        let env = read(&path)?.unwrap_or_default();
        write(&path, &yaml::put_env(&env, "OPENAI_API_KEY", key))
    }

    fn public(&self) -> Value {
        json!({"name": self.name, "dir": self.folder, "isDefault": self.default})
    }

    /// `buildEntry`
    fn entry(&self) -> Answer {
        let text = self.yaml()?;
        let model = yaml::parse_model(&text);
        let about = read(&self.folder.join("profile.yaml"))?.unwrap_or_default();
        let name = Regex::new(r#"(?m)^display_name:[ \t]*["']?([^"'\r\n]+)["']?"#);
        let name = name.map_err(|_| Refusal::Failed)?;
        let name = name
            .captures(&about)
            .map(|name| js::trim(&name[1]).to_owned());
        let command = format!("hermes -p {}", self.name);
        let known = |name: &str| Some(&model[name]).filter(|value| js::truthy(value));
        Ok((
            200,
            json!({
                "name": self.name, "dir": self.folder, "isDefault": self.default,
                "displayName": name, "command": if self.default { "hermes" } else { &command },
                "alias": (!self.default).then_some(&self.name),
                "model": known("default"), "baseUrl": known("base_url"),
                "has9Router": points_here(&text),
            }),
        ))
    }

    /// `listProfiles`: a folder without one of Hermes' own files is not a profile.
    fn all() -> Result<Vec<Self>, Refusal> {
        let root = Self::at("")?;
        let folder = root.folder.join("profiles");
        let mut names: Vec<String> = match fs::read_dir(&folder) {
            Ok(files) => {
                let folders = files
                    .flatten()
                    .filter(|file| file.file_type().is_ok_and(|kind| kind.is_dir()));
                folders
                    .filter_map(|file| file.file_name().into_string().ok())
                    .collect()
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(broken(&folder, &error)),
        };
        let own = [
            "config.yaml",
            ".env",
            "SOUL.md",
            "profile.yaml",
            "auth.json",
            "state.db",
        ];
        names.retain(|name| {
            Self::is_profile_name(name)
                && own.iter().any(|file| folder.join(name).join(file).exists())
        });
        names.sort_by(|a, b| by_name(a, b));
        let rest = names.iter().map(|name| Self::at(name));
        std::iter::once(Ok(root)).chain(rest).collect()
    }
}

fn points_here(text: &str) -> bool {
    yaml::is_local(&yaml::parse_model(text))
        || yaml::is_local(&yaml::parse_delegation(text))
        || yaml::parse_roles(text).values().any(yaml::is_local)
}

fn hermes_status(profile: &str) -> Answer {
    if !on_path("hermes") && !Hermes::at("")?.config().exists() {
        let message = "Hermes Agent is not installed";
        return Ok((
            200,
            json!({"installed": false, "settings": null, "message": message}),
        ));
    }
    let hermes = Hermes::existing(profile)?;
    let text = hermes.yaml()?;
    let stt = yaml::parse_stt(&text);
    let answer = json!({
        "installed": true, "profile": hermes.public(),
        "settings": {
            "model": yaml::parse_model(&text), "delegation": yaml::parse_delegation(&text),
            "auxiliary": yaml::parse_roles(&text), "stt": stt,
        },
        "has9Router": points_here(&text), "has9RouterStt": yaml::is_our_stt(&stt),
        "configPath": hermes.config(),
    });
    Ok((200, answer))
}

/// `applyToAllProfiles` for one profile: the status, and the model or the reason.
fn refresh(hermes: &Hermes, url: &str, key: &str, model: &str) -> Result<Value, Refusal> {
    let skipped =
        |reason: String| Ok(json!({"profile": hermes.name, "status": "skipped", "reason": reason}));
    let mut text = hermes.yaml()?;
    let main = yaml::parse_model(&text);
    let own = main["default"].as_str().unwrap_or_default();
    let model = if own.is_empty() { model } else { own };
    if model.is_empty() {
        return skipped("no main model configured".into());
    }
    if !own.is_empty() && !yaml::is_ours(&main) {
        let provider = main["provider"].as_str().unwrap_or("unknown");
        return skipped(format!(
            "main model uses provider \"{provider}\" — configure this profile individually"
        ));
    }
    text = yaml::put_model(&text, model, url);
    if !own.is_empty() {
        let delegation = yaml::parse_delegation(&text);
        if let Some(model) = delegation["model"]
            .as_str()
            .filter(|_| yaml::is_ours(&delegation))
        {
            text = yaml::put_delegation(&text, model, url);
        }
        for (role, block) in yaml::parse_roles(&text) {
            if let Some(model) = block["model"].as_str().filter(|_| yaml::is_ours(&block)) {
                text = yaml::put_role(&text, &role, model, url);
            }
        }
    }
    hermes.save(&text, key)?;
    Ok(json!({"profile": hermes.name, "status": "updated", "model": model}))
}

fn is_yes(value: &Value) -> bool {
    value == true || value == "true" || value == "1"
}

fn hermes_apply(query: &Value, body: &[u8]) -> Answer {
    let body = object(body)?;
    let or_query = |name: &str| {
        if body[name].is_null() {
            &query[name]
        } else {
            &body[name]
        }
    };
    let mut chosen = Vec::new();
    for pair in body["selections"].as_array().into_iter().flatten() {
        let (role, model) = (text(pair, "role"), text(pair, "model"));
        if !role.is_empty() && !model.is_empty() {
            if !role
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            {
                return Err(bad("role has a character that is not allowed"));
            }
            chosen.push((role, plain(model, "model")?));
        }
    }
    if chosen.is_empty() && !text(&body, "model").is_empty() {
        chosen.push(("default", plain(text(&body, "model"), "model")?));
    }
    let main = chosen
        .iter()
        .find(|(role, _)| *role == "default")
        .map(|(_, model)| *model);
    let audio = Some(&body["audio"]).filter(|audio| js::truthy(audio));
    let url = plain(text(&body, "baseUrl"), "baseUrl")?;
    if url.is_empty() || (main.is_none() && audio.is_none()) {
        return Err(bad("baseUrl and model are required"));
    }
    let speech = audio.map(|audio| (is_yes(&audio["enabled"]), js::trim(text(audio, "model"))));
    if speech.is_some_and(|(on, model)| on && model.is_empty()) {
        return Err(bad(
            "audio.model is required when enabling audio transcription",
        ));
    }
    let (url, key) = (with_v1(url), plain(text(&body, "apiKey"), "apiKey")?);
    if is_yes(or_query("applyToAll")) {
        let mut results = Vec::new();
        for hermes in Hermes::all()? {
            let result = refresh(&hermes, &url, key, main.unwrap_or_default());
            results.push(result.unwrap_or_else(|_| {
                let reason = "its files could not be read or written";
                json!({"profile": hermes.name, "status": "failed", "reason": reason})
            }));
        }
        let updated = results
            .iter()
            .filter(|row| row["status"] == "updated")
            .count();
        let answer = json!({
            "success": updated > 0, "bulk": true, "results": results, "updated": updated,
            "skipped": results.len() - updated,
            "message": format!("Updated endpoint on {updated} profile(s)"),
        });
        return Ok((200, answer));
    }
    let hermes = Hermes::existing(or_query("profile").as_str().unwrap_or_default())?;
    let mut new = hermes.yaml()?;
    for (role, model) in chosen {
        new = match role {
            "default" => yaml::put_model(&new, model, &url),
            "delegation" => yaml::put_delegation(&new, model, &url),
            _ => yaml::put_role(&new, role, model, &url),
        };
    }
    match speech {
        Some((true, model)) => new = yaml::put_stt(&new, plain(model, "audio.model")?, &url),
        Some(_) if yaml::is_our_stt(&yaml::parse_stt(&new)) => new = yaml::remove_stt(&new),
        _ => {}
    }
    hermes.save(&new, key)?;
    let message = if hermes.default {
        "Hermes settings applied successfully!".to_owned()
    } else {
        format!("Hermes settings applied to profile \"{}\"!", hermes.name)
    };
    let answer = json!({
        "success": true, "message": message, "profile": hermes.public(),
        "stt9Router": yaml::is_our_stt(&yaml::parse_stt(&new)), "configPath": hermes.config(),
    });
    Ok((200, answer))
}

/// Takes out only the blocks this program wrote.
fn hermes_reset(query: &Value, body: &[u8]) -> Answer {
    let body: Value = serde_json::from_slice(body).unwrap_or_default();
    let profile = if body["profile"].is_null() {
        &query["profile"]
    } else {
        &body["profile"]
    };
    let hermes = Hermes::existing(profile.as_str().unwrap_or_default())?;
    let Some(mut text) = read(&hermes.config())? else {
        let message = "No config file to reset";
        return Ok((
            200,
            json!({"success": true, "profile": hermes.name, "message": message}),
        ));
    };
    let (mut kept, mut roles) = (Vec::new(), Vec::new());
    let main = yaml::parse_model(&text);
    if yaml::is_ours(&main) {
        text = yaml::remove_model(&text);
    } else if !main.is_null() {
        kept.push("model");
    }
    let delegation = yaml::parse_delegation(&text);
    if yaml::is_ours(&delegation) {
        text = yaml::remove_delegation(&text);
    } else if !delegation.is_null() {
        kept.push("delegation");
    }
    for (role, block) in yaml::parse_roles(&text) {
        if yaml::is_ours(&block) {
            text = yaml::remove_role(&text, &role);
            roles.push(role);
        }
    }
    let stt = yaml::parse_stt(&text);
    let our_stt = yaml::is_our_stt(&stt);
    if our_stt {
        text = yaml::remove_stt(&text);
    }
    if !yaml::parse_stt(&text).is_null() {
        kept.push("stt");
    }
    hermes.save(text.trim_start_matches('\n'), "")?;
    let place = if hermes.default {
        String::new()
    } else {
        format!(" in profile \"{}\"", hermes.name)
    };
    let removed = json!({
        "model": yaml::is_ours(&main), "delegation": yaml::is_ours(&delegation),
        "auxiliary": roles, "stt": our_stt,
    });
    let answer = json!({
        "success": true, "profile": hermes.name, "removed": removed, "kept": kept,
        "message": format!("{PROVIDER} model blocks removed{place}"),
    });
    Ok((200, answer))
}

fn all_statuses() -> Answer {
    let status = |tool: &str| {
        let answer = match tool {
            "claude" => claude_status(),
            "codex" => codex_status(),
            "hermes" => hermes_status(""),
            _ => return Value::Null,
        };
        answer.map_or(Value::Null, |(_, answer)| answer)
    };
    let all: Map<String, Value> = TOOLS
        .iter()
        .map(|tool| ((*tool).to_owned(), status(tool)))
        .collect();
    Ok((200, Value::Object(all)))
}

fn run(database: &Database, method: &str, uri: &Uri, body: &[u8]) -> (u16, Value) {
    let query = Query::<Vec<(String, String)>>::try_from_uri(uri);
    let query = query
        .map(|Query(pairs)| pairs)
        .unwrap_or_default()
        .into_iter()
        .rev();
    let query: Map<String, Value> = query.map(|(name, value)| (name, json!(value))).collect();
    let query = Value::Object(query);
    let _turn = (method != "GET").then(|| EDITING.lock().unwrap_or_else(PoisonError::into_inner));
    let (answer, failure) = match (method, uri.path().trim_start_matches("/api/cli-tools/")) {
        ("GET", "all-statuses") => (all_statuses(), "read the tools"),
        ("GET", "claude-settings") => (claude_status(), "check claude settings"),
        ("POST", "claude-settings") => (claude_apply(body), "update claude settings"),
        ("DELETE", "claude-settings") => (claude_reset(), "reset claude settings"),
        ("GET", "codex-settings") => (codex_status(), "check codex settings"),
        ("POST", "codex-settings") => (codex_apply(body), "update codex settings"),
        ("DELETE", "codex-settings") => (codex_reset(database), "reset codex settings"),
        ("GET", "codex-profiles") => (codex_profiles(), "read profiles"),
        ("POST", "codex-profiles") => (save_codex_profile(body), "save profile"),
        ("DELETE", "codex-profiles") => (delete_codex_profile(body), "delete profile"),
        ("GET", "hermes-settings") => (
            hermes_status(text(&query, "profile")),
            "check hermes settings",
        ),
        ("POST", "hermes-settings") => (hermes_apply(&query, body), "update hermes settings"),
        ("DELETE", "hermes-settings") => (hermes_reset(&query, body), "reset hermes settings"),
        ("GET", "hermes-profiles") => {
            let rows = Hermes::all().and_then(|all| {
                let rows = all.iter().map(|hermes| hermes.entry().map(|(_, row)| row));
                rows.collect::<Result<Vec<_>, _>>()
            });
            (
                rows.map(|rows| (200, json!({"profiles": rows}))),
                "list hermes profiles",
            )
        }
        _ => (Err(missing("Not found")), ""),
    };
    finish(answer, failure)
}

pub async fn handle(req: Request) -> Response {
    serve(req, run).await
}
