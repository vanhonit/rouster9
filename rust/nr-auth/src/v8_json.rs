//! `JSON.parse` as V8 (Node 24) behaves: the value, or the message of the `SyntaxError`.
//!
//! The handlers of `src/app/api/*/route.js` answer `{ "error": message }` with status 500 for a
//! body that is not JSON, so the message text is part of the HTTP contract. Positions count
//! UTF-16 code units, as V8 does. The rules here were measured against Node 24.19.0 with
//! `rust/testkit/b1-json-diff.mjs`; when Node is upgraded, re-run it.

use serde_json::{Map, Number, Value};

/// A successful parse, with the two places a Rust value cannot hold what V8 holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Parsed {
    pub value: Value,
    /// A number V8 reads as an infinity (`1e400`): null here, serde_json has no non-finite number.
    pub non_finite: bool,
    /// A string holding a lone `\uD800` escape: V8 keeps the code unit, here it is U+FFFD.
    pub lone_surrogate: bool,
}

/// A parse failure: the text of the `SyntaxError`.
///
/// A message can hold one UTF-16 code unit that is not a character (the first half of an emoji
/// used as an unexpected token): `message()` shows U+FFFD for it, `json()` keeps it the way V8's
/// `JSON.stringify` writes it (`\ud83d`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    units: Vec<u16>,
}

impl ParseError {
    /// The message as V8 prints it, a lone surrogate code unit replaced by U+FFFD.
    pub fn message(&self) -> String {
        String::from_utf16_lossy(&self.units)
    }

    /// `JSON.stringify` of the message, as V8 writes it (a lone surrogate as `\ud83d`).
    pub fn json(&self) -> String {
        json_string_literal(&self.units)
    }
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&String::from_utf16_lossy(&self.units))
    }
}

/// `JSON.parse(text)`: the value, or the message of the `SyntaxError`.
pub fn parse(text: &str) -> Result<Value, String> {
    parse_exact(text)
        .map(|parsed| parsed.value)
        .map_err(|e| e.message())
}

/// `JSON.parse(text)` with everything the port has to know about the value.
pub fn parse_exact(text: &str) -> Result<Parsed, ParseError> {
    if matches!(text, "undefined" | "NaN" | "Infinity") {
        let units: Vec<u16> = format!("\"{text}\" is not valid JSON")
            .encode_utf16()
            .collect();
        return Err(ParseError { units });
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut parser = Parser {
        units: &units,
        pos: 0,
        lone_surrogate: false,
        non_finite: false,
    };
    let value = parser.value()?;
    parser.ws();
    if parser.pos < parser.units.len() {
        let pos = parser.pos;
        let units: Vec<u16> = format!(
            "Unexpected non-whitespace character after JSON{}",
            parser.position(pos)
        )
        .encode_utf16()
        .collect();
        return Err(ParseError { units });
    }
    Ok(Parsed {
        value,
        non_finite: parser.non_finite,
        lone_surrogate: parser.lone_surrogate,
    })
}

struct Parser<'a> {
    units: &'a [u16],
    pos: usize,
    lone_surrogate: bool,
    non_finite: bool,
}

const QUOTE: u16 = 0x22;
const BACKSLASH: u16 = 0x5C;

fn is_digit(c: u16) -> bool {
    (0x30..=0x39).contains(&c)
}

impl Parser<'_> {
    fn peek(&self) -> Option<u16> {
        self.units.get(self.pos).copied()
    }

    fn ws(&mut self) {
        while matches!(self.peek(), Some(0x20 | 0x09 | 0x0A | 0x0D)) {
            self.pos += 1;
        }
    }

    /// The position suffix V8 appends to most messages (` in JSON` is part of the message text
    /// there; `Unexpected non-whitespace character after JSON` has none).
    fn position(&self, pos: usize) -> String {
        let before = &self.units[..pos.min(self.units.len())];
        let mut line = 1;
        let mut line_start = 0;
        let mut i = 0;
        while i < before.len() {
            // A line ends at LF, at CRLF (one terminator) or at a lone CR.
            if before[i] == 0x0A || before[i] == 0x0D {
                line += 1;
                i += usize::from(before[i] == 0x0D && before.get(i + 1) == Some(&0x0A));
                line_start = i + 1;
            }
            i += 1;
        }
        format!(
            " at position {pos} (line {line} column {})",
            pos - line_start + 1
        )
    }

    fn located(&self, what: &str, pos: usize) -> ParseError {
        ParseError {
            units: format!("{what} in JSON{}", self.position(pos))
                .encode_utf16()
                .collect(),
        }
    }

    fn end(&self) -> ParseError {
        ParseError {
            units: "Unexpected end of JSON input".encode_utf16().collect(),
        }
    }

    /// `Unexpected token 'X', "<19 code units around the position>" is not valid JSON`.
    /// `Unexpected token 'X', "<the text, or 10 code units either side of the position>" is not
    /// valid JSON`. A text of at most 20 code units is quoted whole; beyond that V8 prints the
    /// window `[position - 10, position + 10)` with dots before it once the position is at least
    /// 10 (even when the window then starts at the first character) and dots after it whenever
    /// the text continues past the window.
    fn token(&self, pos: usize) -> ParseError {
        let len = self.units.len();
        let mut units: Vec<u16> = "Unexpected token '".encode_utf16().collect();
        units.push(self.units[pos]);
        units.extend("', ".encode_utf16());
        if len > 20 {
            let start = pos.saturating_sub(10);
            if pos >= 10 {
                units.extend("...".encode_utf16());
            }
            let stop = (pos + 10).min(len);
            units.push(QUOTE);
            units.extend_from_slice(&self.units[start..stop]);
            units.push(QUOTE);
            if stop < len {
                units.extend("...".encode_utf16());
            }
        } else {
            units.push(QUOTE);
            units.extend_from_slice(self.units);
            units.push(QUOTE);
        }
        units.extend(" is not valid JSON".encode_utf16());
        ParseError { units }
    }

    fn value(&mut self) -> Result<Value, ParseError> {
        self.ws();
        match self.peek() {
            None => Err(self.end()),
            Some(0x7B) => self.object(),
            Some(0x5B) => self.array(),
            Some(QUOTE) => self.string().map(Value::String),
            Some(0x2D | 0x30..=0x39) => self.number(),
            Some(0x74) => self.literal(b"true", Value::Bool(true)),
            Some(0x66) => self.literal(b"false", Value::Bool(false)),
            Some(0x6E) => self.literal(b"null", Value::Null),
            Some(_) => Err(self.token(self.pos)),
        }
    }

    /// A literal is read character by character: the mismatching one is the unexpected token.
    fn literal(&mut self, word: &[u8], value: Value) -> Result<Value, ParseError> {
        let start = self.pos;
        for (i, expected) in word.iter().enumerate() {
            match self.units.get(start + i) {
                None => return Err(self.end()),
                Some(c) if *c == u16::from(*expected) => {}
                Some(_) => return Err(self.token(start + i)),
            }
        }
        self.pos = start + word.len();
        Ok(value)
    }

    fn digits(&mut self) {
        while self.peek().is_some_and(is_digit) {
            self.pos += 1;
        }
    }

    fn number(&mut self) -> Result<Value, ParseError> {
        let start = self.pos;
        if self.peek() == Some(0x2D) {
            self.pos += 1;
            if !self.peek().is_some_and(is_digit) {
                return Err(self.located("No number after minus sign", self.pos));
            }
        }
        if self.peek() == Some(0x30) {
            self.pos += 1;
            if self.peek().is_some_and(is_digit) {
                return Err(self.located("Unexpected number", self.pos));
            }
        } else {
            self.digits();
        }
        if self.peek() == Some(0x2E) {
            self.pos += 1;
            if !self.peek().is_some_and(is_digit) {
                return Err(self.located("Unterminated fractional number", self.pos));
            }
            self.digits();
        }
        if matches!(self.peek(), Some(0x65 | 0x45)) {
            self.pos += 1;
            if matches!(self.peek(), Some(0x2B | 0x2D)) {
                self.pos += 1;
            }
            if !self.peek().is_some_and(is_digit) {
                return Err(self.located("Exponent part is missing a number", self.pos));
            }
            self.digits();
        }
        let text: String = self.units[start..self.pos]
            .iter()
            .map(|c| char::from(*c as u8))
            .collect();
        // A number V8 reads as an infinity has no serde_json value: the body then carries null,
        // which is what `JSON.stringify` prints for it too.
        match serde_json::from_str::<Number>(&text) {
            Ok(number) => Ok(Value::Number(number)),
            Err(_) => {
                self.non_finite = true;
                Ok(Value::Null)
            }
        }
    }

    fn string(&mut self) -> Result<String, ParseError> {
        self.pos += 1;
        let mut out: Vec<u16> = Vec::new();
        loop {
            match self.peek() {
                None => return Err(self.located("Unterminated string", self.pos)),
                Some(QUOTE) => {
                    self.pos += 1;
                    break;
                }
                Some(BACKSLASH) => self.escape(&mut out)?,
                Some(c) if c <= 0x1F => {
                    return Err(self.located("Bad control character in string literal", self.pos));
                }
                Some(c) => {
                    out.push(c);
                    self.pos += 1;
                }
            }
        }
        match String::from_utf16(&out) {
            Ok(text) => Ok(text),
            Err(_) => {
                self.lone_surrogate = true;
                Ok(String::from_utf16_lossy(&out))
            }
        }
    }

    fn escape(&mut self, out: &mut Vec<u16>) -> Result<(), ParseError> {
        self.pos += 1;
        let escaped = match self.peek() {
            None => return Err(self.end()),
            Some(c) => c,
        };
        self.pos += 1;
        match escaped {
            QUOTE | BACKSLASH | 0x2F => out.push(escaped),
            0x62 => out.push(8),
            0x66 => out.push(12),
            0x6E => out.push(10),
            0x72 => out.push(13),
            0x74 => out.push(9),
            0x75 => {
                let mut code = 0u16;
                for _ in 0..4 {
                    let digit = match self.peek() {
                        None => return Err(self.located("Bad Unicode escape", self.pos)),
                        Some(c) if (0x30..=0x39).contains(&c) => c - 0x30,
                        Some(c) if (0x61..=0x66).contains(&c) => c - 0x61 + 10,
                        Some(c) if (0x41..=0x46).contains(&c) => c - 0x41 + 10,
                        Some(_) => return Err(self.located("Bad Unicode escape", self.pos)),
                    };
                    code = code * 16 + digit;
                    self.pos += 1;
                }
                out.push(code);
            }
            _ => return Err(self.located("Bad escaped character", self.pos - 1)),
        }
        Ok(())
    }

    fn array(&mut self) -> Result<Value, ParseError> {
        self.pos += 1;
        let mut items = Vec::new();
        self.ws();
        if self.peek() == Some(0x5D) {
            self.pos += 1;
            return Ok(Value::Array(items));
        }
        loop {
            items.push(self.value()?);
            self.ws();
            match self.peek() {
                Some(0x2C) => self.pos += 1,
                Some(0x5D) => {
                    self.pos += 1;
                    return Ok(Value::Array(items));
                }
                _ => return Err(self.located("Expected ',' or ']' after array element", self.pos)),
            }
        }
    }

    fn object(&mut self) -> Result<Value, ParseError> {
        self.pos += 1;
        let mut map = Map::new();
        self.ws();
        if self.peek() == Some(0x7D) {
            self.pos += 1;
            return Ok(Value::Object(map));
        }
        loop {
            self.ws();
            if self.peek() != Some(QUOTE) {
                return Err(self.located("Expected property name or '}'", self.pos));
            }
            let key = self.string()?;
            self.ws();
            if self.peek() != Some(0x3A) {
                return Err(self.located("Expected ':' after property name", self.pos));
            }
            self.pos += 1;
            let value = self.value()?;
            // A repeated key keeps its place and takes the last value, as JSON.parse does.
            map.insert(key, value);
            self.ws();
            match self.peek() {
                Some(0x2C) => {
                    self.pos += 1;
                    self.ws();
                    if self.peek() != Some(QUOTE) {
                        return Err(self.located("Expected double-quoted property name", self.pos));
                    }
                }
                Some(0x7D) => {
                    self.pos += 1;
                    return Ok(Value::Object(map));
                }
                _ => return Err(self.located("Expected ',' or '}' after property value", self.pos)),
            }
        }
    }
}

/// `JSON.stringify` of a string held as UTF-16 code units, as V8 writes it: the two-character
/// escapes, `\u00XX` for the other control characters, and a lone surrogate as `\udXXX`.
fn json_string_literal(units: &[u16]) -> String {
    let mut out = String::from("\"");
    let mut i = 0;
    while i < units.len() {
        let c = units[i];
        match c {
            QUOTE => out.push_str("\\\""),
            BACKSLASH => out.push_str("\\\\"),
            8 => out.push_str("\\b"),
            12 => out.push_str("\\f"),
            10 => out.push_str("\\n"),
            13 => out.push_str("\\r"),
            9 => out.push_str("\\t"),
            0xDC00..=0xDFFF => out.push_str(&format!("\\u{c:04x}")),
            0xD800..=0xDBFF => match units.get(i + 1) {
                Some(low) if (0xDC00..=0xDFFF).contains(low) => {
                    let code =
                        0x10000 + ((u32::from(c) - 0xD800) << 10) + (u32::from(*low) - 0xDC00);
                    out.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
                    i += 1;
                }
                _ => out.push_str(&format!("\\u{c:04x}")),
            },
            0..=0x1F => out.push_str(&format!("\\u{c:04x}")),
            _ => out.push(char::from_u32(u32::from(c)).unwrap_or('\u{FFFD}')),
        }
        i += 1;
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::{parse, parse_exact};

    fn error(text: &str) -> String {
        parse_exact(text)
            .err()
            .map(|e| e.message())
            .unwrap_or_default()
    }

    #[test]
    fn end_of_input() {
        for text in ["", " ", "\t\n", "[", "tru", "{\"a\":", "\"\\"] {
            assert_eq!(error(text), "Unexpected end of JSON input", "{text:?}");
        }
    }

    #[test]
    fn unexpected_token_carries_a_window_of_the_text() {
        assert_eq!(error("a"), "Unexpected token 'a', \"a\" is not valid JSON");
        assert_eq!(
            error("[tru]"),
            "Unexpected token ']', \"[tru]\" is not valid JSON"
        );
        assert_eq!(
            error("[1,]"),
            "Unexpected token ']', \"[1,]\" is not valid JSON"
        );
        assert_eq!(
            error("[12345678901234567890,trunull,12345678901234567890]"),
            "Unexpected token 'n', ...\"567890,trunull,12345\"... is not valid JSON"
        );
        assert_eq!(
            error("abcdefghi0123456789xabcdefgh"),
            "Unexpected token 'a', \"abcdefghi0\"... is not valid JSON"
        );
    }

    #[test]
    fn the_three_words_have_their_own_message() {
        assert_eq!(error("undefined"), "\"undefined\" is not valid JSON");
        assert_eq!(error("NaN"), "\"NaN\" is not valid JSON");
        assert_eq!(error("Infinity"), "\"Infinity\" is not valid JSON");
        assert_eq!(
            error("undefinedx"),
            "Unexpected token 'u', \"undefinedx\" is not valid JSON"
        );
        assert_eq!(
            error(" undefined "),
            "Unexpected token 'u', \" undefined \" is not valid JSON"
        );
    }

    #[test]
    fn structural_messages() {
        assert_eq!(
            error("{"),
            "Expected property name or '}' in JSON at position 1 (line 1 column 2)"
        );
        assert_eq!(
            error("{a:1}"),
            "Expected property name or '}' in JSON at position 1 (line 1 column 2)"
        );
        assert_eq!(
            error("{\"a\""),
            "Expected ':' after property name in JSON at position 4 (line 1 column 5)"
        );
        assert_eq!(
            error("{\"a\":1"),
            "Expected ',' or '}' after property value in JSON at position 6 (line 1 column 7)"
        );
        assert_eq!(
            error("{\"a\":1,"),
            "Expected double-quoted property name in JSON at position 7 (line 1 column 8)"
        );
        assert_eq!(
            error("{\"a\":1,}"),
            "Expected double-quoted property name in JSON at position 7 (line 1 column 8)"
        );
        assert_eq!(
            error("[1"),
            "Expected ',' or ']' after array element in JSON at position 2 (line 1 column 3)"
        );
        assert_eq!(
            error("[1 2]"),
            "Expected ',' or ']' after array element in JSON at position 3 (line 1 column 4)"
        );
    }

    #[test]
    fn number_messages() {
        assert_eq!(
            error("-"),
            "No number after minus sign in JSON at position 1 (line 1 column 2)"
        );
        assert_eq!(
            error("[-]"),
            "No number after minus sign in JSON at position 2 (line 1 column 3)"
        );
        assert_eq!(
            error("-Infinity"),
            "No number after minus sign in JSON at position 1 (line 1 column 2)"
        );
        assert_eq!(
            error("01"),
            "Unexpected number in JSON at position 1 (line 1 column 2)"
        );
        assert_eq!(
            error("[-01]"),
            "Unexpected number in JSON at position 3 (line 1 column 4)"
        );
        assert_eq!(
            error("[1.]"),
            "Unterminated fractional number in JSON at position 3 (line 1 column 4)"
        );
        assert_eq!(
            error("1.e"),
            "Unterminated fractional number in JSON at position 2 (line 1 column 3)"
        );
        assert_eq!(
            error("1e+"),
            "Exponent part is missing a number in JSON at position 3 (line 1 column 4)"
        );
    }

    #[test]
    fn string_messages() {
        assert_eq!(
            error("\"x"),
            "Unterminated string in JSON at position 2 (line 1 column 3)"
        );
        assert_eq!(
            error("\"😀"),
            "Unterminated string in JSON at position 3 (line 1 column 4)"
        );
        assert_eq!(
            error("\"\\u"),
            "Bad Unicode escape in JSON at position 3 (line 1 column 4)"
        );
        assert_eq!(
            error("\"\\u12G4\""),
            "Bad Unicode escape in JSON at position 5 (line 1 column 6)"
        );
        assert_eq!(
            error("\"\\q\""),
            "Bad escaped character in JSON at position 2 (line 1 column 3)"
        );
        assert_eq!(
            error("[\"x\n\"]"),
            "Bad control character in string literal in JSON at position 3 (line 1 column 4)"
        );
    }

    #[test]
    fn after_the_value() {
        assert_eq!(
            error("nullx"),
            "Unexpected non-whitespace character after JSON at position 4 (line 1 column 5)"
        );
        assert_eq!(
            error("[1] \n x"),
            "Unexpected non-whitespace character after JSON at position 6 (line 2 column 2)"
        );
        assert_eq!(
            error("[1]\u{a0}"),
            "Unexpected non-whitespace character after JSON at position 3 (line 1 column 4)"
        );
    }

    #[test]
    fn a_lone_surrogate_token_is_kept_as_an_escape() {
        let err = parse_exact("[😀]")
            .err()
            .map(|e| e.json())
            .unwrap_or_default();
        // `json()` is JSON.stringify of the message: the snippet's own quotes are escaped in it.
        assert_eq!(
            err,
            "\"Unexpected token '\\ud83d', \\\"[😀]\\\" is not valid JSON\""
        );
    }

    #[test]
    fn values() {
        assert_eq!(
            parse("{\"a\":1,\"a\":2}")
                .ok()
                .and_then(|v| v.get("a").cloned()),
            Some(serde_json::json!(2))
        );
        assert_eq!(parse("[]\r\n").ok(), Some(serde_json::json!([])));
        let parsed = parse_exact("1e400").ok().map(|p| (p.value, p.non_finite));
        assert_eq!(parsed, Some((serde_json::Value::Null, true)));
        assert!(
            parse_exact("\"\\ud800\"")
                .ok()
                .is_some_and(|p| p.lone_surrogate)
        );
        assert!(parse("[1]\u{feff}").is_err());
    }
}
