//! JavaScript string semantics the originals rely on.

/// The ECMAScript WhiteSpace + LineTerminator set: what `String.prototype.trim` strips and what
/// the regex class `\s` matches. Unlike Rust's `char::is_whitespace`, it includes U+FEFF and
/// excludes U+0085 (NEL).
pub fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{0009}'
            | '\u{000A}'
            | '\u{000B}'
            | '\u{000C}'
            | '\u{000D}'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// `String.prototype.trim`.
pub fn trim(s: &str) -> &str {
    s.trim_matches(is_js_whitespace)
}

#[cfg(test)]
mod tests {
    use super::*;

    // node -e 'console.log(JSON.stringify(["\u0085a\u0085".trim(), "\ufeff\u00a0a\u3000\n".trim()]))'
    // => ["\u0085a\u0085","a"]
    #[test]
    fn trim_matches_js() {
        assert_eq!(trim("\u{85}a\u{85}"), "\u{85}a\u{85}");
        assert_eq!(trim("\u{feff}\u{a0}a\u{3000}\n"), "a");
    }
}
