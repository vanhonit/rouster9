//! Answers the corpus of `rust/testkit/token-saver-diff.mjs`, one JSON line per row.
//! Usage: savers_probe CORPUS OUT
use std::io::{BufRead as _, BufReader, BufWriter, Write as _};

use nr_savers::{
    FetchFailure, HeadroomFetch, HeadroomOptions, PxpipeTransform, compress_with_headroom,
    compress_with_pxpipe, format_headroom_log, format_headroom_size_log, format_pxpipe_log,
    inject_caveman, inject_custom_prompt, inject_ponytail, inject_system_prompt,
    is_headroom_phantom_savings,
};
use serde_json::{Value, json};

/// Plays the scripted answer of a row and notes the request.
struct Script<'a> {
    answer: &'a Value,
    calls: Vec<Value>,
}

impl HeadroomFetch for Script<'_> {
    fn post_json(
        &mut self,
        url: &str,
        body: String,
        limit: f64,
    ) -> Result<(u16, String), FetchFailure> {
        self.calls.push(json!([url, body, nr_jsw::number(limit)]));
        if let Some(message) = self.answer["fail"].as_str() {
            return Err(FetchFailure {
                code: self.answer["code"].as_str().map(str::to_owned),
                message: message.to_owned(),
            });
        }
        let status = self.answer["status"].as_u64().unwrap_or(200) as u16;
        Ok((
            status,
            self.answer["text"].as_str().unwrap_or_default().to_owned(),
        ))
    }
}

impl PxpipeTransform for Script<'_> {
    fn transform(
        &mut self,
        body: &str,
        model: &Value,
        min: f64,
        _: f64,
    ) -> Result<Option<Value>, String> {
        self.calls.push(json!([body, model, nr_jsw::number(min)]));
        if let Some(message) = self.answer["throw"].as_str() {
            return Err(message.to_owned());
        }
        Ok(Some(self.answer["result"].clone()).filter(|result| !result.is_null()))
    }
}

fn word(row: &Value, key: &str) -> String {
    row[key].as_str().unwrap_or_default().to_owned()
}

fn setting(row: &Value, key: &str) -> Value {
    row.get(key).cloned().unwrap_or_else(nr_jsw::undefined)
}

fn answer(row: &Value) -> Value {
    let mut body = row["body"].clone();
    let format = word(row, "format");
    match row["fn"].as_str().unwrap_or_default() {
        "system" => inject_system_prompt(&mut body, &format, &word(row, "prompt")),
        "caveman" => inject_caveman(&mut body, &format, &word(row, "level")),
        "ponytail" => inject_ponytail(&mut body, &format, &word(row, "level")),
        "custom" => {
            let done = inject_custom_prompt(&mut body, &format, &row["prompt"], &row["pairs"]);
            return json!({"id": row["id"], "done": done, "body": body});
        }
        "headroom" => {
            let options = HeadroomOptions {
                enabled: row["enabled"] != false,
                url: word(row, "url"),
                model: setting(row, "model"),
                format,
                compress_user_messages: row["user"] == true,
                timeout_ms: setting(row, "timeoutMs"),
            };
            let mut script = Script {
                answer: &row["answer"],
                calls: Vec::new(),
            };
            let mut seen = json!({});
            let stats = compress_with_headroom(&mut body, &options, &mut script, &mut seen);
            let logs = json!([
                format_headroom_log(&stats),
                format_headroom_size_log(&seen),
                is_headroom_phantom_savings(&stats, &seen),
            ]);
            return json!({
                "id": row["id"], "stats": stats, "body": body, "calls": script.calls,
                "reason": seen["reason"], "endpoint": seen["endpoint"], "before": seen["before"],
                "after": seen["after"], "logs": logs,
            });
        }
        "pxpipe" => {
            let mut script = Script {
                answer: &row["answer"],
                calls: Vec::new(),
            };
            let missing = row["answer"].is_null();
            let mut clock = 1000.0;
            let mut now = || {
                clock += 7.0;
                clock
            };
            let (min, limit) = (setting(row, "minChars"), setting(row, "timeoutMs"));
            let transform: Option<&mut dyn PxpipeTransform> =
                if missing { None } else { Some(&mut script) };
            let model = setting(row, "model");
            let (new, summary) =
                compress_with_pxpipe(&body, &format, &model, &min, &limit, transform, &mut now);
            let log = format_pxpipe_log(&summary);
            return json!({
                "id": row["id"], "new": new, "summary": summary, "body": body,
                "calls": script.calls, "log": log,
            });
        }
        other => return json!({"id": row["id"], "unknown": other}),
    }
    json!({"id": row["id"], "body": body})
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let [_, corpus, out] = args.as_slice() else {
        return Err("usage: savers_probe CORPUS OUT".into());
    };
    let mut out = BufWriter::new(std::fs::File::create(out)?);
    for line in BufReader::new(std::fs::File::open(corpus)?).lines() {
        let row = serde_json::from_str(&line?)?;
        writeln!(out, "{}", nr_jsw::stringify(&answer(&row)))?;
    }
    Ok(())
}
