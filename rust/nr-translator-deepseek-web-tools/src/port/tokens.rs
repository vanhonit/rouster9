use fancy_regex::Regex as FancyRegex;
use nr_jsw::is_undefined;
use regex::Regex;
use serde_json::{Map, Value};

#[derive(Clone, Debug)]
pub struct Token {
    pub start: usize,
    pub end: usize,
    pub closing: bool,
    pub suffix: String,
    pub attrs: String,
}
#[derive(Clone, Debug)]
pub struct Block {
    pub open: Token,
    pub close: Token,
    pub inner_start: usize,
    pub inner_end: usize,
}

pub fn tokenize_tool_tags(text: &str) -> Vec<Token> {
    let re = match Regex::new(r#"<(\/?)((?:tool_call|tool))(:[A-Za-z0-9_.+-]+)?((?:\s[^>]*)?)\/?>"#)
    {
        Ok(re) => re,
        Err(_) => return Vec::new(),
    };
    re.captures_iter(text)
        .filter_map(|c| {
            let m = c.get(0)?;
            Some(Token {
                start: m.start(),
                end: m.end(),
                closing: c.get(1).is_some_and(|x| x.as_str() == "/"),
                suffix: c
                    .get(3)
                    .map_or(String::new(), |x| x.as_str()[1..].to_string()),
                attrs: c.get(4).map_or(String::new(), |x| x.as_str().to_string()),
            })
        })
        .collect()
}
pub fn pair_tool_blocks(tokens: &[Token], len: usize) -> Vec<Block> {
    let mut stack = Vec::new();
    let mut out = Vec::new();
    for t in tokens {
        if !t.closing {
            stack.push(t.clone());
        } else if let Some(open) = stack.pop() {
            out.push(Block {
                inner_start: open.end,
                inner_end: t.start,
                open,
                close: t.clone(),
            });
        }
    }
    for open in stack {
        let close = Token {
            start: len,
            end: len,
            closing: true,
            suffix: String::new(),
            attrs: String::new(),
        };
        out.push(Block {
            inner_start: open.end,
            inner_end: len,
            open,
            close,
        });
    }
    out
}
pub fn get_attr(attrs: &str, name: &str) -> Option<String> {
    let re = Regex::new(&format!(r#"\b{}\s*=\s*("|')"#, regex::escape(name))).ok()?;
    let m = re.captures(attrs)?;
    let q = m.get(1)?.as_str().as_bytes()[0] as char;
    let start = m.get(0)?.end();
    let mut out = String::new();
    let b = attrs.as_bytes();
    let mut i = start;
    while i < b.len() {
        let c = b[i] as char;
        if c == '\\' {
            if i + 1 < b.len() {
                out.push(b[i + 1] as char)
            }
            i += 2;
        } else if c == q {
            break;
        } else {
            out.push(c);
            i += 1
        }
    }
    Some(out)
}
pub fn get_xml_child(inner: &str, tag: &str) -> Option<String> {
    let re = Regex::new(&format!(
        r"(?is)<{}\b[^>]*>(.*?)</{}>",
        regex::escape(tag),
        regex::escape(tag)
    ))
    .ok()?;
    Some(re.captures(inner)?.get(1)?.as_str().trim().to_string())
}
pub fn build_args_from_parameters(inner: &str) -> Option<Value> {
    let re =
        FancyRegex::new(r"(?is)<parameter\b([^>]*?)/?>((?:(?!<parameter\b)[\s\S])*?)</parameter>?")
            .ok()?;
    let mut out = Map::new();
    let matches = re.captures_iter(inner);
    for item in matches {
        let c = item.ok()?;
        let attrs = c.get(1)?.as_str();
        if let Some(n) = get_attr(attrs, "name") {
            let v = get_attr(attrs, "content")
                .or_else(|| c.get(2).map(|x| x.as_str().trim().to_string()))
                .unwrap_or_default();
            out.insert(n, Value::String(v));
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(Value::Object(out))
    }
}
pub fn as_string(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}
pub fn parse_json(raw: &str) -> Option<Value> {
    nr_jsw::parse(raw).filter(|v| !v.is_null() && !is_undefined(v))
}
