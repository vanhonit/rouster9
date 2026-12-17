//! Rust side of the E3 RTK harness (`rust/testkit/e3-rtk-compress-diff.mjs`): run
//! `nr_xlate_shared::rtk_index::compress::compress_messages` over every corpus row and print one
//! JSON line per row, `{id, ret, body, warns}`, exactly as `rust/testkit/e3-rtk-node-probe.mjs`.
//!   cargo run --example e3_rtk_probe -- CORPUS OUT
use serde_json::{Value, json};
use std::io::Write;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(corpus), Some(out)) = (args.next(), args.next()) else {
        eprintln!("usage: e3_rtk_probe CORPUS OUT");
        std::process::exit(2);
    };
    let text = std::fs::read_to_string(corpus)?;
    let mut file = std::io::BufWriter::new(std::fs::File::create(out)?);
    for line in text.lines().filter(|line| !line.is_empty()) {
        let row: Value = serde_json::from_str(line)?;
        if let Some(text) = row.get("detect").and_then(Value::as_str) {
            let name = |answer: Result<Value, String>| {
                answer
                    .ok()
                    .and_then(|v| v.get("$function").cloned())
                    .unwrap_or(Value::Null)
            };
            let detect = name(nr_xlate_shared::rtk_autodetect::detect_filter(json!(text)));
            let auto = name(nr_xlate_shared::rtk_autodetect::auto_detect_filter(json!(
                text
            )));
            let answer = json!({"id": row.get("id"), "detect": detect, "auto": auto});
            writeln!(file, "{answer}")?;
            continue;
        }
        let mut body = row.get("body").cloned().unwrap_or(Value::Null);
        let enabled = row.get("enabled").cloned().unwrap_or(Value::Null);
        let mut warns = Vec::new();
        let ret = nr_xlate_shared::rtk_index::compress::compress_messages(
            &mut body,
            &enabled,
            &mut |message| warns.push(message),
        );
        let answer = json!({"id": row.get("id"), "ret": ret, "body": body, "warns": warns});
        writeln!(file, "{answer}")?;
    }
    file.flush()?;
    Ok(())
}
