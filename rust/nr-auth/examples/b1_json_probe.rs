//! Prints what `nr_auth::v8_json::parse_exact` makes of every case of a cases file, one JSON
//! object per line; `rust/testkit/b1-json-diff.mjs` compares that with Node.
//!
//! `err` is V8's `JSON.stringify` of the message (null when the text parsed), `val` the compact
//! JSON of the value (null when it did not).

use nr_auth::v8_json::parse_exact;
use serde_json::{Value, json};
use std::{env, fs};

fn main() {
    let path = env::args().nth(1).unwrap_or_default();
    let data = fs::read_to_string(&path).unwrap_or_default();
    let cases: Vec<Value> = serde_json::from_str(&data).unwrap_or_default();
    for (index, case) in cases.iter().enumerate() {
        let Some(text) = case.get("text").and_then(Value::as_str) else {
            println!("{}", json!({"index": index, "skip": true}));
            continue;
        };
        let line = match parse_exact(text) {
            Ok(parsed) => json!({
                "index": index,
                "err": Value::Null,
                "val": serde_json::to_string(&parsed.value).unwrap_or_default(),
                "sur": parsed.lone_surrogate,
                "nonfinite": parsed.non_finite,
            }),
            Err(e) => json!({
                "index": index,
                "err": e.json(),
                "val": Value::Null,
                "sur": false,
                "nonfinite": false,
            }),
        };
        println!("{line}");
    }
}
