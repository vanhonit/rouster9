//! Runs the scenarios of rust/testkit/combo-diff.mjs through `ComboRun`.
use nr_chat_handler::combo::{ComboRun, Observed, PeekState, Step};
use nr_chat_handler::smart::Smart;
use serde_json::{Value, json};

const NOW: f64 = 1_700_000_000_000.0;

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}

fn observe(run: &mut ComboRun, answer: &Value) -> Result<(), String> {
    if let Some(message) = answer["throw"].as_str() {
        return run.observe(&Observed::Thrown(message), NOW);
    }
    let Some(chunks) = answer["sse"].as_array() else {
        return run.observe(
            &Observed::Answer {
                status: answer["status"].as_i64().unwrap_or(200),
                status_text: text(&answer["statusText"]),
                headers: &answer["headers"],
                body: text(&answer["body"]),
            },
            NOW,
        );
    };
    let mut peek = PeekState::default();
    for chunk in chunks {
        let bytes: Vec<u8> = serde_json::from_value(chunk.clone()).map_err(|e| e.to_string())?;
        if peek.push(&bytes)? {
            break;
        }
    }
    let stalled = answer["stall"] == true && !peek.has_content();
    if !stalled && !peek.has_content() {
        peek.finish()?;
    }
    run.observe(
        &Observed::Stream {
            has_content: stalled || peek.has_content(),
            finish_reason: &peek.finish_reason(),
        },
        NOW,
    )
}

fn run_one(request: &Value) -> Result<Value, String> {
    let models = serde_json::from_value(request["models"].clone()).map_err(|e| e.to_string())?;
    let (body, name) = (&request["body"], text(&request["name"]));
    let date = nr_chat_seams::js_date_get_time;
    let mut asked = 0;
    let mut run = if request["strategy"] == "smart" {
        let now = NOW + request["later"].as_f64().unwrap_or(0.0);
        let smart = Smart::new(
            name,
            models,
            request["session"].as_str(),
            &request["own"],
            now,
        );
        let choice = if smart.asks_router() {
            asked += 1;
            request["choice"].clone()
        } else {
            Value::Null
        };
        ComboRun::in_order(body, smart.order(&choice, now)?, date)?
    } else {
        let strategy = text(&request["strategy"]);
        ComboRun::new(body, models, name, strategy, &request["sticky"], date)?
    };
    let (mut calls, mut waits) = (Vec::new(), Vec::new());
    let made = loop {
        match run.next_step(NOW) {
            Step::Call(model) => {
                let answer = &request["answers"][calls.len()];
                calls.push(model);
                observe(&mut run, answer)?;
            }
            Step::Wait(ms) => waits.push(ms),
            Step::Member(index) => break json!({"member": index}),
            Step::Answer(answer) => break answer,
        }
    };
    Ok(json!({"calls": calls, "waits": waits, "asked": asked, "result": made}))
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
