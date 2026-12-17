//! WHATWG `Headers` as the executor reads a response: `response.headers.get(name)` and
//! `[...response.headers.entries()]` (names lowercased, sorted by name, repeated values joined
//! with `, `). Request headers are built by the executor as a plain object in insertion order
//! (`Vec<(String, String)>`), never normalized here.

/// Lowercases an HTTP header name the way `Headers` does (ASCII case folding).
pub fn lowercase_name(name: &str) -> String {
    name.chars().map(|c| c.to_ascii_lowercase()).collect()
}

/// The entries a `Headers` instance yields: names lowercased, sorted by name (stable for equal
/// names), the values of one name joined with `, ` in first-seen order, each value trimmed of
/// outer HTTP whitespace.
pub fn normalize_response_headers(pairs: &[(String, String)]) -> Vec<(String, String)> {
    let mut sorted: Vec<(String, String)> = Vec::with_capacity(pairs.len());
    for (name, value) in pairs {
        sorted.push((
            lowercase_name(name),
            value.trim_matches([' ', '\t']).to_owned(),
        ));
    }
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out: Vec<(String, String)> = Vec::with_capacity(sorted.len());
    for (name, value) in sorted {
        match out.last_mut() {
            Some((last_name, last_value)) if *last_name == name => {
                last_value.push_str(", ");
                last_value.push_str(&value);
            }
            _ => out.push((name, value)),
        }
    }
    out
}

/// `headers.get(name)`: case-insensitive on a normalized list, `None` when absent.
pub fn get_header<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let wanted = lowercase_name(name);
    pairs
        .iter()
        .find(|(key, _)| *key == wanted)
        .map(|(_, value)| value.as_str())
}

/// An ordered JSON object of the pairs (insertion order kept: `serde_json` with
/// `preserve_order`).
pub fn headers_object(pairs: &[(String, String)]) -> serde_json::Value {
    let mut map = serde_json::Map::with_capacity(pairs.len());
    for (name, value) in pairs {
        map.insert(name.clone(), serde_json::Value::String(value.clone()));
    }
    serde_json::Value::Object(map)
}

/// The entries of a plain headers object in key order; a name that appears twice under different
/// spellings keeps both (the original's object does too).
pub fn object_entries(headers: &serde_json::Value) -> Vec<(String, String)> {
    match headers {
        serde_json::Value::Object(map) => map
            .iter()
            .map(|(name, value)| (name.clone(), nr_jsw::to_string(value)))
            .collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[test]
    fn response_headers_are_lowercased_sorted_and_joined() {
        let out = normalize_response_headers(&pairs(&[
            ("Content-Type", " application/json "),
            ("x-b", "2"),
            ("X-A", "1"),
            ("x-a", "3"),
        ]));
        assert_eq!(
            out,
            pairs(&[
                ("content-type", "application/json"),
                ("x-a", "1, 3"),
                ("x-b", "2"),
            ])
        );
        assert_eq!(get_header(&out, "Content-Type"), Some("application/json"));
        assert_eq!(get_header(&out, "missing"), None);
    }

    #[test]
    fn a_headers_object_keeps_the_builders_order() {
        let object = headers_object(&pairs(&[("Content-Type", "a"), ("Authorization", "b")]));
        assert_eq!(
            nr_jsw::stringify(&object),
            r#"{"Content-Type":"a","Authorization":"b"}"#
        );
        assert_eq!(
            object_entries(&object),
            pairs(&[("Content-Type", "a"), ("Authorization", "b")])
        );
    }
}
