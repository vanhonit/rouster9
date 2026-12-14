use regex::Regex;

fn replace_with<F>(text: &str, pattern: &str, replacement: F) -> String
where
    F: Fn(&regex::Captures<'_>) -> String,
{
    Regex::new(pattern)
        .expect("literal regex") // INFALLIBLE: literal regex compiles
        .replace_all(text, replacement)
        .into_owned()
}

// file.js:615-631
pub fn normalize_dsml_invoke_markup(text: &str) -> String {
    if !text.contains("DSML") {
        return text.to_owned();
    }
    let opens = replace_with(
        text,
        r#"<[｜|]{1,2}DSML[｜|]{1,2}\s+(calls|invoke|parameter)([^>]*)>"#,
        |caps| {
            let tag = caps[1].to_ascii_lowercase();
            if tag == "calls" {
                return String::new();
            }
            let attrs = &caps[2];
            let name = crate::translator_deepseek_web_tools::tokens::get_attr(attrs, "name")
                .map(|v| format!(r#" name="{v}""#))
                .unwrap_or_default();
            if tag == "invoke" {
                format!("<tool{name}>")
            } else {
                format!("<parameter{name}>")
            }
        },
    );
    replace_with(
        &opens,
        r#"</[｜|]{1,2}DSML[｜|]{1,2}\s+(calls|invoke|parameter)\s*>"#,
        |caps| match caps[1].to_ascii_lowercase().as_str() {
            "calls" => String::new(),
            "invoke" => "</tool>".into(),
            _ => "</parameter>".into(),
        },
    )
}

// file.js:636-682
pub fn normalize_deep_seek_markup(input: &str) -> String {
    let mut text = normalize_dsml_invoke_markup(input);
    let has_shape = Regex::new(r"(?i)[｜|]{1,2}DSML[｜|]{1,2}")
        .expect("literal regex") // INFALLIBLE: literal regex compiles
        .is_match(&text)
        || Regex::new(r"(?i)<parameter\b")
            .expect("literal regex") // INFALLIBLE: literal regex compiles
            .is_match(&text)
        || Regex::new(r"(?i)</(?:parameter|invoke|arguments|calls|tool_calls|function_calls)>")
            .expect("literal regex") // INFALLIBLE: literal regex compiles
            .is_match(&text)
        || text.contains("This response is AI-generated, for reference only.");
    if !has_shape {
        return text;
    }
    text = Regex::new(r"(?i)\s*This response is AI-generated, for reference only\.\s*$")
        .expect("literal regex") // INFALLIBLE: literal regex compiles
        .replace(&text, "")
        .into_owned();
    text = Regex::new(
        r"(?i)</?(?:[｜|]{1,2})DSML(?:[｜|]{1,2})\s*(?:calls|tool_calls|function_calls)>",
    )
    .expect("literal regex") // INFALLIBLE: literal regex compiles
    .replace_all(&text, "")
    .into_owned();
    text = Regex::new(r"(?i)<(/?)(?:(?:[｜|]{1,2})DSML(?:[｜|]{1,2})\s*)?invoke\b")
        .expect("literal regex") // INFALLIBLE: literal regex compiles
        .replace_all(&text, |c: &regex::Captures| format!("<{}tool", &c[1]))
        .into_owned();
    text = Regex::new(r"(?i)<(/?)(?:(?:[｜|]{1,2})DSML(?:[｜|]{1,2})\s*)?parameter\b")
        .expect("literal regex") // INFALLIBLE: literal regex compiles
        .replace_all(&text, |c: &regex::Captures| format!("<{}parameter", &c[1]))
        .into_owned();
    text = Regex::new(r"(?i)}\s*</(?:parameter|invoke|calls|tool_calls|function_calls)>")
        .expect("literal regex") // INFALLIBLE: literal regex compiles
        .replace_all(&text, |c: &regex::Captures| {
            c[0].trim_end_matches('>')
                .trim_end_matches(|x: char| x.is_whitespace())
                .to_owned()
        })
        .into_owned();
    let bare = Regex::new(r"(?i)<parameter\b")
        .expect("literal regex") // INFALLIBLE: literal regex compiles
        .is_match(&text);
    let tool = Regex::new(r"(?i)<tool\b")
        .expect("literal regex") // INFALLIBLE: literal regex compiles
        .is_match(&text);
    if bare && !tool {
        text = Regex::new(r"(?is)((?:<parameter\b.*?</parameter>\s*)+)")
            .expect("literal regex") // INFALLIBLE: literal regex compiles
            .replace_all(&text, "<tool>$1</tool>")
            .into_owned();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalizes_invoke() {
        assert_eq!(
            normalize_dsml_invoke_markup("<｜｜DSML｜｜ invoke name=\"x\">a</｜｜DSML｜｜ invoke>"),
            "<tool name=\"x\">a</tool>"
        );
    }
}
