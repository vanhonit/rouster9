//! Runs the scenarios of rust/testkit/fusion-diff.mjs through `Fusion`, on a clock of its own.
use nr_chat_handler::fusion::{Fusion, Next, Quorum, Settled, panel_body, panel_text};
use serde_json::{Value, json};

fn last(next: Next, body: &Value, calls: &mut Vec<Value>) -> Value {
    let (model, body) = match next {
        Next::Answer(answer) => return answer,
        Next::Direct(model) => (model, body.clone()),
        Next::Judge { model, body } => (model, body),
    };
    calls.push(json!({"model": model, "body": body, "panel": false}));
    json!("member")
}

fn run_one(request: &Value) -> Result<Value, String> {
    let body = &request["body"];
    let models: Vec<String> =
        serde_json::from_value(request["models"].clone()).map_err(|error| error.to_string())?;
    let mut calls = Vec::new();
    let fusion = match Fusion::new(&models, &request["own"]) {
        Ok(fusion) => fusion,
        Err(next) => {
            let result = last(next, body, &mut calls);
            return Ok(json!({"calls": calls, "at": 0, "result": result}));
        }
    };
    let sent = panel_body(body)?;
    for model in &fusion.panel {
        calls.push(json!({"model": model, "body": sent, "panel": true}));
    }
    let mut arrivals: Vec<(u64, usize)> = (0..fusion.panel.len())
        .filter_map(|index| Some((request["answers"][index]["at"].as_u64()?, index)))
        .collect();
    arrivals.sort_unstable();
    let mut quorum = Quorum::new(&fusion);
    let mut deadline = fusion.hard_timeout_ms;
    let mut texts = vec![None; fusion.panel.len()];
    let mut ended = None;
    for (at, index) in arrivals {
        if at >= deadline {
            break;
        }
        let answer = &request["answers"][index];
        let ok = answer["status"]
            .as_i64()
            .is_some_and(|status| (200..300).contains(&status));
        if ok {
            let parsed = nr_jsw::parse(answer["body"].as_str().unwrap_or_default());
            texts[index] = Some(panel_text(&parsed.unwrap_or(Value::Null))?);
        }
        match quorum.settle(ok) {
            Settled::Wait => {}
            Settled::StartGrace => deadline = deadline.min(at + fusion.grace_ms),
            Settled::All => {
                ended = Some(at);
                break;
            }
        }
    }
    let answers: Vec<(String, String)> = fusion
        .panel
        .iter()
        .cloned()
        .zip(texts)
        .filter_map(|(model, text)| Some((model, text.filter(|text| !text.is_empty())?)))
        .collect();
    let result = last(fusion.conclude(body, &answers), body, &mut calls);
    Ok(json!({"calls": calls, "at": ended.unwrap_or(deadline), "result": result}))
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (input, output) = (args.next().expect("input"), args.next().expect("output"));
    let runs: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(input).expect("read")).expect("json");
    let results: Vec<Value> = runs
        .iter()
        .map(|run| run_one(run).unwrap_or_else(|error| json!({"error": error})))
        .collect();
    std::fs::write(output, serde_json::to_string(&results).expect("encode")).expect("write");
}
