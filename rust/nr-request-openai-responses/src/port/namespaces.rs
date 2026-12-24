//! `prepareTools` (openai-responses.js:19-90): the tools Codex groups in a namespace, as plain
//! tools with a stable alias. The answer's translation finds the original by that alias.
use nr_jsw::props::opt;
use nr_jsw::{js_trim, stringify, to_string, truthy, undefined};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const FUNCTION: &str = "function";
const CUSTOM: &str = "custom";
const NAMESPACE: &str = "namespace";
const DEFAULT_NAMESPACE: &str = "functions";
const READABLE_NAME_LENGTH: usize = 28;
const DIGEST_LENGTH: usize = 24;

/// `typeof name === "string" && name.trim().length > 0`.
fn valid_name(name: &Value) -> Option<&str> {
    name.as_str().filter(|name| !js_trim(name).is_empty())
}

fn is_callable(kind: &Value) -> bool {
    kind == FUNCTION || kind == CUSTOM
}

/// A JS `Map` with string keys: the order of the first `set` stays.
struct Entries<T>(Vec<(String, T)>);

impl<T> Entries<T> {
    fn get(&self, key: &str) -> Option<&T> {
        let found = self.0.iter().find(|(name, _)| name == key);
        found.map(|(_, value)| value)
    }

    fn set(&mut self, key: &str, value: T) {
        match self.0.iter_mut().find(|(name, _)| name == key) {
            Some(entry) => entry.1 = value,
            None => self.0.push((key.to_owned(), value)),
        }
    }
}

struct Aliases {
    names: Entries<String>,
    /// Spellings a provider may echo; `None` where one stands for several tools.
    spellings: Entries<Option<String>>,
    reserved: Vec<String>,
}

impl Aliases {
    /// `flattenName`.
    fn flatten(&mut self, namespace: &Value, name: &str) -> String {
        if valid_name(namespace).is_none() {
            let known = self.spellings.get(name).cloned().flatten();
            return known.unwrap_or_else(|| name.to_owned());
        }
        let key = stringify(&json!([namespace, name]));
        if let Some(alias) = self.names.get(&key) {
            return alias.clone();
        }
        // The expression works on UTF-16 units: a character outside the BMP gives two `_`.
        let label: String = name
            .encode_utf16()
            .map(|unit| match u8::try_from(unit).map(char::from) {
                Ok(c) if c.is_ascii_alphanumeric() || c == '_' || c == '-' => c,
                _ => '_',
            })
            .take(READABLE_NAME_LENGTH)
            .collect();
        let mut attempt = 0;
        let alias = loop {
            let digest = Sha256::digest(format!("{key}:{attempt}").as_bytes());
            let hash: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
            let alias = format!("ns_{label}_{}", &hash[..DIGEST_LENGTH]);
            if !self.reserved.contains(&alias) {
                break alias;
            }
            attempt += 1;
        };
        self.reserved.push(alias.clone());
        self.names.set(&key, alias.clone());
        alias
    }

    fn remember(&mut self, spelling: &str, alias: Option<&str>) {
        let known = self.spellings.get(spelling).is_some();
        let alias = alias.filter(|_| !known).map(str::to_owned);
        self.spellings.set(spelling, alias);
    }
}

pub struct Prepared {
    pub tools: Vec<Value>,
    pub choice: Option<Value>,
    aliases: Aliases,
    namespaces: Entries<Value>,
}

impl Prepared {
    /// The name of a call in the history; it may name a tool this turn no longer declares.
    pub fn flatten(&mut self, namespace: &Value, name: &str) -> String {
        self.aliases.flatten(namespace, name)
    }

    /// `new Map([[RESPONSES_NAMESPACES, namespaces]])`, or nothing without a namespace.
    pub fn tool_name_map(self) -> Option<Value> {
        let entries: Vec<Value> = self
            .namespaces
            .0
            .into_iter()
            .map(|(name, identity)| json!([name, identity]))
            .collect();
        (!entries.is_empty()).then(|| {
            let key = nr_xlate_shared::response_openai_responses::namespaces_key();
            json!({"$map": [[key, {"$map": entries}]]})
        })
    }
}

/// `[..].filter(Boolean).join("\n\n")`.
fn description(group: &Value, tool: &Value) -> String {
    let title = json!(format!("Namespace: {}.", to_string(&opt(group, "name"))));
    [title, opt(group, "description"), opt(tool, "description")]
        .iter()
        .filter(|part| truthy(part))
        .map(to_string)
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// `None` for declarations that contradict each other and for a choice of a tool that is not there.
pub fn prepare_tools(tools: &[Value], choice: &Value) -> Option<Prepared> {
    let is_group = |tool: &Value| opt(tool, "type") == NAMESPACE;
    let mut reserved = Vec::new();
    for tool in tools.iter().filter(|tool| !is_group(tool)) {
        let chat_name = opt(&opt(tool, "function"), "name");
        let name = if truthy(&chat_name) {
            chat_name
        } else {
            opt(tool, "name")
        };
        reserved.extend(valid_name(&name).map(str::to_owned));
    }
    let mut aliases = Aliases {
        names: Entries(Vec::new()),
        spellings: Entries(Vec::new()),
        reserved,
    };
    let mut namespaces: Entries<Value> = Entries(Vec::new());
    let mut flat = Vec::new();
    for group in tools {
        if !is_group(group) {
            flat.push(group.clone());
            continue;
        }
        let group_name = opt(group, "name");
        let (Some(space), Value::Array(members)) = (valid_name(&group_name), opt(group, "tools"))
        else {
            continue;
        };
        for tool in &members {
            let (kind, tool_name) = (opt(tool, "type"), opt(tool, "name"));
            let Some(plain) = valid_name(&tool_name).filter(|_| is_callable(&kind)) else {
                continue;
            };
            let alias = aliases.flatten(&group_name, plain);
            if let Some(previous) = namespaces.get(&alias) {
                if previous["type"] != kind {
                    return None;
                }
                continue;
            }
            let identity = json!({"namespace": space, "name": plain, "type": kind});
            namespaces.set(&alias, identity);
            aliases.remember(&format!("{space}.{plain}"), Some(&alias));
            aliases.remember(plain, (space == DEFAULT_NAMESPACE).then_some(&alias));
            flat.push(json!({
                "type": kind, "name": alias, "parameters": opt(tool, "parameters"),
                "strict": opt(tool, "strict"), "format": opt(tool, "format"),
                "description": description(group, tool)
            }));
        }
    }
    // Only a spelling that can mean one tool is accepted when a provider echoes it.
    let reserved = &aliases.reserved;
    let spellings = &mut aliases.spellings.0;
    spellings.retain(|(spelling, alias)| alias.is_some() && !reserved.contains(spelling));
    for (spelling, alias) in spellings.iter() {
        let identity = alias.as_deref().and_then(|alias| namespaces.get(alias));
        if let Some(identity) = identity.cloned() {
            namespaces.set(spelling, identity);
        }
    }
    let mut prepared = Prepared {
        tools: flat,
        choice: None,
        aliases,
        namespaces,
    };
    let kind = opt(choice, "type");
    if is_callable(&kind) {
        let mut requested = opt(choice, "name");
        if !truthy(&requested) {
            requested = opt(&opt(choice, "function"), "name");
        }
        let space = opt(choice, "namespace");
        let name = prepared.flatten(&space, valid_name(&requested)?);
        let known = prepared.namespaces.get(&name);
        let known_kind = known.map_or_else(undefined, |identity| identity["type"].clone());
        if (truthy(&space) || known.is_some()) && known_kind != kind {
            return None;
        }
        prepared.choice = Some(json!({"type": FUNCTION, "function": {"name": name}}));
    }
    Some(prepared)
}
