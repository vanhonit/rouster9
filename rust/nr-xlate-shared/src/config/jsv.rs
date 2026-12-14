use serde_json::Value;

pub fn js_trim(s: &str) -> String {
    s.trim_matches(|c: char| {
        matches!(
            c,
            '\u{0009}'
                | '\u{000b}'
                | '\u{000c}'
                | '\u{0020}'
                | '\u{00a0}'
                | '\u{feff}'
                | '\u{1680}'
                | '\u{2000}'
                ..='\u{200a}'
                    | '\u{2028}'
                    | '\u{2029}'
                    | '\u{202f}'
                    | '\u{205f}'
                    | '\u{3000}'
                    | '\u{000a}'
                    | '\u{000d}'
        )
    })
    .to_string()
}

pub fn js_to_string(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => crate::js::number_to_string(n.as_f64().unwrap_or(f64::NAN)),
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .map(|x| {
                if x.is_null() || crate::js::is_undefined(x) {
                    "".into()
                } else {
                    js_to_string(x)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
    }
}

pub fn js_number(v: &Value) -> f64 {
    match v {
        Value::Null => 0.0,
        Value::Bool(b) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => parse_number_string(s),
        Value::Array(a) => {
            if a.is_empty() {
                0.0
            } else if a.len() == 1 {
                js_number(&Value::String(js_to_string(&a[0])))
            } else {
                f64::NAN
            }
        }
        _ => f64::NAN,
    }
}

fn parse_number_string(s: &str) -> f64 {
    let t = js_trim(s);
    if t.is_empty() {
        return 0.0;
    }
    if matches!(t.as_str(), "Infinity" | "+Infinity") {
        return f64::INFINITY;
    }
    if t.starts_with('-') && t.len() == "-Infinity".len() && t.ends_with("Infinity") {
        return -f64::INFINITY;
    }
    // NonDecimalIntegerLiteral: 0x/0X, 0o/0O, 0b/0B, no sign, at least one digit.
    let radix = match t.get(..2) {
        Some("0x" | "0X") => 16,
        Some("0o" | "0O") => 8,
        Some("0b" | "0B") => 2,
        _ => 0,
    };
    if radix != 0 {
        let digits = &t[2..];
        if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
            return f64::NAN;
        }
        // Accumulate in f64 like JS (no i64 overflow for long literals).
        return digits
            .chars()
            .filter_map(|c| c.to_digit(radix))
            .fold(0.0, |acc, d| acc * f64::from(radix) + f64::from(d));
    }
    // StrDecimalLiteral: [+-] (digits [. digits?] | . digits) [(e|E) [+-] digits]
    if is_str_decimal_literal(t.as_str()) {
        return t.parse().unwrap_or(f64::NAN);
    }
    f64::NAN
}

fn is_str_decimal_literal(t: &str) -> bool {
    let b = t.strip_prefix(['+', '-']).unwrap_or(t).as_bytes();
    let int_len = b.iter().take_while(|c| c.is_ascii_digit()).count();
    let mut i = int_len;
    let mut frac_len = 0;
    if b.get(i) == Some(&b'.') {
        i += 1;
        frac_len = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
        i += frac_len;
    }
    if int_len + frac_len == 0 {
        return false;
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let exp_len = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
        if exp_len == 0 {
            return false;
        }
        i += exp_len;
    }
    i == b.len()
}

/// JS `parseInt(s, 10)`: JS-trim, optional sign, leading ASCII digits; `None` is NaN.
pub fn js_parse_int(s: &str) -> Option<f64> {
    let t = js_trim(s);
    let bytes = t.as_bytes();
    let mut i = 0;
    if bytes.first().is_some_and(|b| *b == b'+' || *b == b'-') {
        i = 1;
    }
    let start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == start {
        None
    } else {
        t[..i].parse().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // node -e 'console.log([Number("0X1F"),Number("0B11"),Number("0O17"),Number("-0x1"),Number("0x-1"),
    //   Number("+inf"),Number("-nan"),Number("1_0"),Number(" 1e3 "),Number("Infinityx"),Number("+.5"),
    //   Number("5."),Number("."),Number("1e"),Number("0x"),Number("0xFFFFFFFFFFFFFFFFFF")])'
    #[test]
    fn js_number_string_grammar() {
        let n = |s: &str| js_number(&json!(s));
        assert_eq!(n("0X1F"), 31.0);
        assert_eq!(n("0B11"), 3.0);
        assert_eq!(n("0O17"), 15.0);
        for nan in [
            "-0x1",
            "0x-1",
            "+inf",
            "-nan",
            "inf",
            "1_0",
            "Infinityx",
            ".",
            "1e",
            "0x",
            "+",
        ] {
            assert!(n(nan).is_nan(), "{nan}");
        }
        assert_eq!(n(" 1e3 "), 1000.0);
        assert_eq!(n("+.5"), 0.5);
        assert_eq!(n("5."), 5.0);
        assert_eq!(n("0xFFFFFFFFFFFFFFFFFF"), 4.722366482869645e21);
    }

    // node -e 'console.log([parseInt(" 12abc",10),parseInt("-5",10),parseInt("+-5",10),parseInt("0x10",10),parseInt("\u00a07",10)])'
    #[test]
    fn js_parse_int_prefix() {
        assert_eq!(js_parse_int(" 12abc"), Some(12.0));
        assert_eq!(js_parse_int("-5"), Some(-5.0));
        assert_eq!(js_parse_int("+-5"), None);
        assert_eq!(js_parse_int("0x10"), Some(0.0));
        assert_eq!(js_parse_int("\u{a0}7"), Some(7.0));
    }
}
