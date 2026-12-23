//! Text edits of the Hermes `config.yaml` that leave everything else in the file as it is:
//! src/app/api/cli-tools/hermes-settings/hermesYaml.js. Proof: rust/testkit/cli-tools-diff.mjs.
use nr_db::js;
use regex::{NoExpand, Regex};
use serde_json::{Map, Value, json};

const KEY_REF: &str = "${OPENAI_API_KEY}";

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("patterns are constants and checked names")
}

/// A top-level block; group 1 is its indented body.
fn block_re(name: &str) -> Regex {
    re(&[
        r"(?m)^",
        name,
        r":[ \t]*\r?\n((?:[ \t]+.*\r?\n?|[ \t]*\r?\n)*)",
    ]
    .concat())
}

/// A block two spaces in; group 1 is its body.
fn child_re(name: &str) -> Regex {
    re(&[
        r"(?m)^  ",
        name,
        r":[ \t]*\r?\n((?:[ \t]{4,}.*\r?\n?|[ \t]*\r?\n)*)",
    ]
    .concat())
}

/// `model: ""`, which a new installation has.
fn scalar_re() -> Regex {
    re(r"(?m)^model:[ \t]*[^\r\n]*\r?\n?")
}

fn replace(text: &str, pattern: &Regex, new: &str) -> String {
    pattern.replacen(text, 1, NoExpand(new)).into_owned()
}

fn body_of(text: &str, pattern: &Regex) -> Option<String> {
    let found = pattern.captures(text)?;
    Some(
        found
            .get(1)
            .map_or(String::new(), |body| body.as_str().to_owned()),
    )
}

/// `text` ending in a line break, unless it is empty.
fn closed(text: &str) -> String {
    let end = if text.is_empty() || text.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    format!("{text}{end}")
}

fn without_first_breaks(text: &str) -> String {
    text.trim_start_matches('\n').to_owned()
}

fn fields(body: &str, names: &[&str]) -> Value {
    let read = |name: &str| {
        let line = re(&[r"(?m)^[ \t]+", name, r#":[ \t]*["']?([^"'\r\n]+)["']?"#].concat());
        body_of(body, &line).map(|value| js::trim(&value).to_owned())
    };
    let pairs = names
        .iter()
        .map(|name| ((*name).to_owned(), json!(read(name))));
    Value::Object(pairs.collect())
}

/// The fields of a top-level block, null without one.
pub fn parse_model(yaml: &str) -> Value {
    let names = ["default", "provider", "base_url", "api_key"];
    body_of(yaml, &block_re("model")).map_or(Value::Null, |body| fields(&body, &names))
}

pub fn parse_delegation(yaml: &str) -> Value {
    let names = ["model", "provider", "base_url"];
    body_of(yaml, &block_re("delegation")).map_or(Value::Null, |body| fields(&body, &names))
}

pub fn parse_roles(yaml: &str) -> Map<String, Value> {
    let body = body_of(yaml, &block_re("auxiliary")).unwrap_or_default();
    let role = re(r"(?m)^  ([A-Za-z0-9_]+):[ \t]*\r?\n((?:[ \t]{4,}.*\r?\n?|[ \t]*\r?\n)*)");
    let roles = role.captures_iter(&body);
    let roles = roles.map(|role| {
        (
            role[1].to_owned(),
            fields(&role[2], &["model", "provider", "base_url"]),
        )
    });
    roles.collect()
}

pub fn put_model(yaml: &str, model: &str, url: &str) -> String {
    let block = format!(
        "model:\n  default: \"{model}\"\n  provider: \"custom\"\n  base_url: \"{url}\"\n  api_key: {KEY_REF}\n"
    );
    for pattern in [block_re("model"), scalar_re()] {
        if pattern.is_match(yaml) {
            return replace(yaml, &pattern, &block);
        }
    }
    if yaml.is_empty() {
        block
    } else {
        format!("{block}\n{yaml}")
    }
}

pub fn put_delegation(yaml: &str, model: &str, url: &str) -> String {
    let block = format!(
        "delegation:\n  model: \"{model}\"\n  provider: \"custom\"\n  base_url: \"{url}\"\n  api_key: {KEY_REF}\n"
    );
    let pattern = block_re("delegation");
    if pattern.is_match(yaml) {
        replace(yaml, &pattern, &block)
    } else {
        closed(yaml) + &block
    }
}

/// `role` holds only letters, digits and `_`.
pub fn put_role(yaml: &str, role: &str, model: &str, url: &str) -> String {
    let block = format!(
        "  {role}:\n    provider: \"custom\"\n    model: \"{model}\"\n    base_url: \"{url}\"\n    api_key: {KEY_REF}\n"
    );
    let (all, own) = (block_re("auxiliary"), child_re(role));
    let Some(body) = body_of(yaml, &all) else {
        return format!("{}auxiliary:\n{block}", closed(yaml));
    };
    let body = if own.is_match(&body) {
        replace(&body, &own, &block)
    } else {
        closed(&body) + &block
    };
    replace(yaml, &all, &format!("auxiliary:\n{body}"))
}

pub fn remove_model(yaml: &str) -> String {
    let pattern = [block_re("model"), scalar_re()];
    let pattern = pattern.iter().find(|pattern| pattern.is_match(yaml));
    pattern.map_or(yaml.to_owned(), |pattern| {
        without_first_breaks(&replace(yaml, pattern, ""))
    })
}

pub fn remove_delegation(yaml: &str) -> String {
    replace(yaml, &block_re("delegation"), "")
}

pub fn remove_role(yaml: &str, role: &str) -> String {
    let all = block_re("auxiliary");
    let Some(body) = body_of(yaml, &all) else {
        return yaml.to_owned();
    };
    let body = replace(&body, &child_re(role), "");
    if js::trim(&body).is_empty() {
        return replace(yaml, &all, "");
    }
    replace(yaml, &all, &format!("auxiliary:\n{body}"))
}

/// A block this program wrote.
pub fn is_ours(block: &Value) -> bool {
    block["provider"] == "custom"
}

/// A block that points at this machine.
pub fn is_local(block: &Value) -> bool {
    let url = block["base_url"].as_str().unwrap_or_default();
    is_ours(block)
        && ["localhost", "127.0.0.1", "0.0.0.0"]
            .iter()
            .any(|host| url.contains(host))
}

/// The speech-to-text block, null without one.
pub fn parse_stt(yaml: &str) -> Value {
    let Some(body) = body_of(yaml, &block_re("stt")) else {
        return Value::Null;
    };
    let line_re = re(r"^( +)([A-Za-z0-9_]+):[ \t]*(.*)$");
    let quotes = re(r#"^[ \t]*["']|["'][ \t]*$"#);
    let bare = |value: &str| json!(js::trim(&quotes.replace_all(value, "")));
    let (mut direct, mut openai, mut inside) = (Map::new(), Map::new(), false);
    for line in body
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
    {
        let depth = line.len() - line.trim_start_matches(' ').len();
        let found = line_re.captures(line);
        if depth == 2 && !line[2..].starts_with(char::is_whitespace) && line.len() > 2 {
            inside = false;
            if let Some(found) = found {
                if found[3].is_empty() {
                    inside = &found[2] == "openai";
                } else {
                    direct.insert(found[2].to_owned(), bare(&found[3]));
                }
            }
        } else if let Some(found) =
            found.filter(|found| inside && depth >= 4 && !found[3].is_empty())
        {
            openai.insert(found[2].to_owned(), bare(&found[3]));
        }
    }
    let [direct, openai] = [direct, openai].map(Value::Object);
    json!({
        "enabled": direct["enabled"], "provider": direct["provider"], "model": openai["model"],
        "base_url": openai["base_url"], "api_key": openai["api_key"],
    })
}

/// Speech-to-text as this program writes it: the key reference tells it from the user's own.
pub fn is_our_stt(stt: &Value) -> bool {
    stt["provider"] == "openai" && js::truthy(&stt["base_url"]) && stt["api_key"] == KEY_REF
}

/// Sets `name` at `indent` in a body.
fn put_line(body: &str, indent: &str, name: &str, value: &str) -> String {
    let line = format!("{indent}{name}: {value}");
    let pattern = re(&["(?m)^", indent, name, r":[^\r\n]*"].concat());
    if pattern.is_match(body) {
        replace(body, &pattern, &line)
    } else {
        format!("{}{line}\n", closed(body))
    }
}

pub fn put_stt(yaml: &str, model: &str, url: &str) -> String {
    let all = block_re("stt");
    let found = body_of(yaml, &all);
    let mut body = found.clone().unwrap_or_default();
    body = put_line(&body, "  ", "enabled", "true");
    body = put_line(&body, "  ", "provider", "\"openai\"");
    let own = child_re("openai");
    let old = body_of(&body, &own);
    let mut inner = old.clone().unwrap_or_default();
    for (name, value) in [
        ("model", format!("\"{model}\"")),
        ("base_url", format!("\"{url}\"")),
        ("api_key", KEY_REF.to_owned()),
    ] {
        inner = put_line(&inner, "    ", name, &value);
    }
    let inner = format!("  openai:\n{inner}");
    body = match old {
        Some(_) => replace(&body, &own, &inner),
        None => closed(&body) + &inner,
    };
    let block = format!("stt:\n{body}");
    match found {
        Some(_) => replace(yaml, &all, &block),
        None => closed(yaml) + &block,
    }
}

/// Takes out only the lines `put_stt` writes.
pub fn remove_stt(yaml: &str) -> String {
    let all = block_re("stt");
    let Some(mut body) = body_of(yaml, &all) else {
        return yaml.to_owned();
    };
    for line in [
        r#"(?m)^  enabled:[ \t]*["']?true["']?[ \t]*\r?\n?"#,
        r#"(?m)^  provider:[ \t]*["']?openai["']?[ \t]*\r?\n?"#,
    ] {
        body = replace(&body, &re(line), "");
    }
    let own = child_re("openai");
    if let Some(mut inner) = body_of(&body, &own) {
        for name in ["model", "base_url", "api_key"] {
            inner = replace(
                &inner,
                &re(&["(?m)^    ", name, r":[^\r\n]*\r?\n?"].concat()),
                "",
            );
        }
        let empty = js::trim(&inner).is_empty();
        let inner = if empty {
            String::new()
        } else {
            format!("  openai:\n{inner}")
        };
        body = replace(&body, &own, &inner);
    }
    if js::trim(&body).is_empty() {
        return without_first_breaks(&replace(yaml, &all, ""));
    }
    replace(yaml, &all, &format!("stt:\n{body}"))
}

/// Sets one line of a `.env` file.
pub fn put_env(text: &str, name: &str, value: &str) -> String {
    let line = format!("{name}={value}");
    let pattern = re(&["(?m)^", name, r"=[^\r\n]*"].concat());
    if pattern.is_match(text) {
        replace(text, &pattern, &line)
    } else {
        format!("{}{line}\n", closed(text))
    }
}
