//! file.js:481-611
use super::tokens::get_attr;
use nr_jsw::stringify;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::sync::LazyLock;

const PIPE: &str = "[｜|]";
const WS: &str = "[\\s\\u{FEFF}]";

fn tag_source(kind: &str) -> String {
    format!(
        r"(?:</?{PIPE}{{2}}DSML{PIPE}{{2}}{WS}*{kind}\b([^>]*)>|<{PIPE}{{2}}DSML{PIPE}{{2}}{WS}*/{WS}*{kind}{WS}*>)"
    )
}

fn tag_re(kind: &str) -> Option<Regex> {
    Regex::new(&format!("(?i){}", tag_source(kind))).ok()
}

pub fn has_dsml_tags(text: &str) -> bool {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)</?[｜|]{2}DSML[｜|]{2}[\s\u{FEFF}]*(?:calls|invoke|parameter)\b")
            .expect("literal regex") // INFALLIBLE: literal regex compiles
    });
    RE.is_match(text)
}

static ANY_TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)</?[｜|]{2}DSML[｜|]{2}[\s\u{FEFF}]*(?:calls|invoke|parameter)\",
        r"b[^>]*>|<[｜|]{2}DSML[｜|]{2}[\s\u{FEFF}]*/[\s\u{FEFF}]*(?:calls|in",
        r"voke|parameter)[\s\u{FEFF}]*>",
    ))
    .expect("literal regex") // INFALLIBLE: literal regex compiles
});

pub fn scrub_dsml_tags(text: &str) -> String {
    ANY_TAG.replace_all(text, "").into_owned()
}

#[derive(Clone, Debug)]
pub struct DsmlCall {
    pub start: usize,
    pub end: usize,
    pub name: String,
    pub args: Map<String, Value>,
}

#[derive(Clone, Debug, Default)]
pub struct DsmlParsed {
    pub calls: Vec<DsmlCall>,
    pub strip: Vec<(usize, usize)>,
}

#[derive(Clone, Debug)]
struct Tag {
    start: usize,
    end: usize,
    attrs: String,
}

fn collect(source: &str, kind: &str, base: usize) -> Vec<Tag> {
    let Some(re) = tag_re(kind) else {
        return Vec::new();
    };
    re.captures_iter(source)
        .filter_map(|c| {
            let m = c.get(0)?;
            Some(Tag {
                start: base + m.start(),
                end: base + m.end(),
                attrs: c.get(1).map_or_else(String::new, |x| x.as_str().into()),
            })
        })
        .collect()
}

fn build(
    open: &Tag,
    close: Option<&Tag>,
    text: &str,
    text_end: usize,
    requested: &Value,
) -> Option<DsmlCall> {
    let raw = get_attr(&open.attrs, "name")?;
    let inner_end = close.map_or(text_end, |x| x.start);
    let inner = text.get(open.end..inner_end)?;
    let params = collect(inner, "parameter", open.end);
    let mut args = Map::new();
    let mut consumed = open.end;
    for (i, p) in params.iter().enumerate() {
        let name = get_attr(&p.attrs, "name");
        let Some(name) = name else { continue };
        let end = params.get(i + 1).map_or(inner_end, |x| x.start);
        let body = text.get(p.end..end)?.trim();
        let value = if body.is_empty() {
            get_attr(&p.attrs, "content").unwrap_or_default()
        } else {
            body.to_owned()
        };
        args.insert(name, Value::String(value));
        consumed = params.get(i + 1).map_or(inner_end, |x| x.end);
    }
    if !args
        .values()
        .any(|v| v.as_str().is_some_and(|x| !x.is_empty()))
    {
        return None;
    }
    let resolved = nr_xlate_shared::translator_web_tools::resolve_requested_tool_name(
        json!(raw),
        requested.clone(),
    )
    .ok()?;
    let name = resolved.as_str().map_or(raw, str::to_owned);
    Some(DsmlCall {
        start: open.start,
        end: close.map_or(consumed, |x| x.end),
        name,
        args,
    })
}

pub fn parse_dsml_blocks(text: &str, requested: &Value) -> DsmlParsed {
    let Some(calls_re) = Regex::new(concat!(
        r"(?i)<[｜|]{2}DSML[｜|]{2}[\s\u{FEFF}]*calls[\s\u{FEFF}]*>([\s\S]*?)",
        r"(?:</[｜|]{2}DSML[｜|]{2}[\s\u{FEFF}]*calls[\s\u{FEFF}]*>|<[｜|]{2",
        r"}DSML[｜|]{2}[\s\u{FEFF}]*/[\s\u{FEFF}]*calls[\s\u{FEFF}]*>)",
    ))
    .ok() else {
        return DsmlParsed::default();
    };
    let mut out = DsmlParsed::default();
    let mut envelopes = Vec::new();
    for c in calls_re.captures_iter(text) {
        let Some(m) = c.get(0) else { continue };
        let body = c.get(1).map_or("", |x| x.as_str());
        let base = c.get(1).map_or(m.end(), |x| x.start());
        envelopes.push((m.start(), m.end()));
        out.strip.push((m.start(), base));
        let _ = body;
        let tags = collect(body, "invoke", base);
        let mut i = 0;
        while i < tags.len() {
            if get_attr(&tags[i].attrs, "name").is_some() {
                if let Some(call) = build(
                    &tags[i],
                    tags.get(i + 1),
                    text,
                    base + body.len(),
                    requested,
                ) {
                    out.calls.push(call);
                }
                if tags.get(i + 1).is_some() {
                    i += 1;
                }
            }
            i += 1;
        }
    }
    let roots: Vec<_> = collect(text, "invoke", 0)
        .into_iter()
        .filter(|t| !envelopes.iter().any(|(s, e)| t.start >= *s && t.end <= *e))
        .collect();
    let mut i = 0;
    while i < roots.len() {
        if get_attr(&roots[i].attrs, "name").is_some() {
            if let Some(call) = build(&roots[i], roots.get(i + 1), text, text.len(), requested) {
                out.calls.push(call);
            }
            if roots.get(i + 1).is_some() {
                i += 1;
            }
        }
        i += 1;
    }
    out.calls.sort_by_key(|x| x.start);
    out
}

pub fn call_arguments(args: &Map<String, Value>) -> String {
    stringify(&Value::Object(args.clone()))
}
