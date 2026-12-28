//! The Rust side of rust/testkit/media-diff.mjs: `media_probe <cases.json> <out.jsonl>`.
//! Each case runs on its own scripted provider; one JSON line per case, in the order of the file.
#![forbid(unsafe_code)]

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use nr_media::net::{Account, Body, FetchError, Net, Part, Reply, Request};
use nr_media::outcome::{MediaResponse, Outcome, Payload, Thrown};
use serde_json::{Value, json};

struct Scripted {
    sent: Mutex<Vec<Value>>,
    answers: Mutex<VecDeque<Value>>,
    /// `Date.now()`: every read moves it by [`TICK_MS`], as in media-diff.mjs.
    clock: AtomicU64,
}

const CLOCK_START: u64 = 1_700_000_000_000;
const TICK_MS: u64 = 150;

fn text_of(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn chunk_bytes(chunk: &Value) -> Result<Vec<u8>, FetchError> {
    if let Some(message) = text_of(&chunk["error"]) {
        return Err(FetchError {
            name: "Error".to_owned(),
            message,
            ..FetchError::default()
        });
    }
    if let Some(encoded) = chunk["b64"].as_str() {
        return STANDARD.decode(encoded).map_err(|error| FetchError {
            name: "BadCase".to_owned(),
            message: error.to_string(),
            ..FetchError::default()
        });
    }
    Ok(chunk["text"].as_str().unwrap_or("").as_bytes().to_vec())
}

impl Scripted {
    fn answer(&self, request: Request) -> Result<Reply, FetchError> {
        let body = match request.body {
            Body::None => Value::Null,
            Body::Text(text) => json!(text),
            // One character per byte, as `toString("latin1")` of media-diff.mjs.
            Body::Bytes(bytes) => json!(bytes.into_iter().map(char::from).collect::<String>()),
            Body::Multipart(_) => json!("NOT_COMPARED"),
        };
        if let Ok(mut sent) = self.sent.lock() {
            sent.push(json!({
                "method": request.method,
                "url": request.url,
                "headers": request.headers,
                "body": body,
            }));
        }
        let step = self.answers.lock().ok().and_then(|mut all| all.pop_front());
        let Some(step) = step else {
            return Err(FetchError {
                name: "Error".to_owned(),
                message: "no scripted answer left".to_owned(),
                ..FetchError::default()
            });
        };
        if let Some(name) = text_of(&step["throw"]) {
            return Err(FetchError {
                name,
                message: text_of(&step["message"]).unwrap_or_default(),
                cause_code: text_of(&step["cause"]["code"]),
                cause_message: text_of(&step["cause"]["message"]),
            });
        }
        // A list of pairs where a name comes twice, as `new Headers` takes it.
        let pairs = step["headers"].as_array().into_iter().flatten();
        let pairs = pairs.filter_map(|pair| Some((text_of(&pair[0])?, text_of(&pair[1])?)));
        let mut headers: Vec<(String, String)> = step["headers"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, value)| (name.to_lowercase(), value.as_str().unwrap_or("").to_owned()))
            .chain(pairs)
            .collect();
        headers.sort_by(|a, b| a.0.cmp(&b.0));
        let chunks: Vec<Result<Vec<u8>, FetchError>> = match step["chunks"].as_array() {
            Some(chunks) => chunks.iter().map(chunk_bytes).collect(),
            None => vec![Ok(step["body"].as_str().unwrap_or("").as_bytes().to_vec())],
        };
        Ok(Reply {
            status: step["status"].as_u64().unwrap_or(200) as u16,
            headers,
            body: Box::pin(futures_util::stream::iter(chunks)),
        })
    }
}

impl Net for Scripted {
    async fn fetch(&self, request: Request) -> Result<Reply, FetchError> {
        self.answer(request)
    }
    async fn fetch_guarded(
        &self,
        request: Request,
        _trusted: &str,
        _max_redirects: u64,
    ) -> Result<Reply, FetchError> {
        self.fetch(request).await
    }
    async fn sleep(&self, _ms: u64) {}
    fn now_ms(&self) -> f64 {
        (self.clock.fetch_add(TICK_MS, Ordering::Relaxed) + TICK_MS) as f64
    }
    fn uuid(&self) -> String {
        "00000000-0000-4000-8000-000000000000".to_owned()
    }
}

struct Recorded(Mutex<Vec<Value>>);

impl Recorded {
    fn push(&self, row: Value) {
        if let Ok(mut rows) = self.0.lock() {
            rows.push(row);
        }
    }
}

impl Account for Recorded {
    async fn refresh(&self, _credentials: &Value) -> Option<Value> {
        None
    }
    async fn refreshed(&self, credentials: &Value) {
        self.push(json!({"ev": "refreshed", "credentials": credentials}));
    }
    async fn succeeded(&self) {
        self.push(json!({"ev": "success"}));
    }
    async fn used(&self, tokens: &Value) {
        self.push(json!({"ev": "usage", "tokens": tokens}));
    }
}

async fn row(
    success: bool,
    response: MediaResponse,
    error: Value,
    usage: Value,
) -> Result<Value, FetchError> {
    let bytes = match response.body {
        Payload::Bytes(bytes) => bytes,
        Payload::Stream(body) => {
            let mut reply = Reply {
                status: response.status,
                headers: Vec::new(),
                body,
            };
            reply.bytes().await?
        }
    };
    Ok(json!({
        "success": success,
        "status": response.status,
        "headers": response.headers,
        "error": error,
        "usage": usage,
        "body": STANDARD.encode(bytes),
    }))
}

fn part_of(part: &Value) -> Part {
    let name = text_of(&part["name"]).unwrap_or_default();
    match part["b64"].as_str() {
        Some(encoded) => Part::File {
            name,
            file_name: text_of(&part["fileName"]).unwrap_or_default(),
            content_type: "audio/wav".to_owned(),
            bytes: STANDARD.decode(encoded).unwrap_or_default(),
        },
        None => Part::Text {
            name,
            value: text_of(&part["value"]).unwrap_or_default(),
        },
    }
}

/// The steps of the app's `nr_media_transcription.rs`, with `ffmpeg` from the PATH.
async fn transcribe(test: &Value, net: &Scripted) -> Result<Outcome, Thrown> {
    use nr_media::errors::create_error_result;
    use nr_media::transcription::{check, decode_arguments, send, wav};
    let broken = |error: std::io::Error| Thrown {
        name: "BadCase".to_owned(),
        message: error.to_string(),
    };
    let parts = test["body"]["parts"].as_array();
    let form: Vec<Part> = parts.into_iter().flatten().map(part_of).collect();
    let checked = match check(&form, &test["credentials"]) {
        Ok(checked) => checked,
        Err((status, message)) => return Ok(create_error_result(status, &message)),
    };
    let folder = std::env::temp_dir().join(format!("media-probe-{}", std::process::id()));
    std::fs::create_dir_all(&folder).map_err(broken)?;
    let (input, output) = (folder.join("input"), folder.join("output"));
    std::fs::write(&input, checked.audio).map_err(broken)?;
    let arguments = decode_arguments(&input, &output);
    let done = std::process::Command::new("ffmpeg")
        .args(arguments)
        .output();
    let done = done.map_err(broken)?.status.success();
    let pcm = done.then(|| std::fs::read(&output).unwrap_or_default());
    std::fs::remove_dir_all(&folder).map_err(broken)?;
    Ok(match wav(pcm) {
        Ok(wav) => send(&checked, &wav, net).await,
        Err((status, message)) => create_error_result(status, &message),
    })
}

/// `resolveSmartChoice` without the account: the decision, or `null`.
async fn route(test: &Value, provider: &str, model: &str, net: &Scripted) -> Outcome {
    use nr_media::systemone::{decide, question};
    let models: Vec<String> = serde_json::from_value(test["models"].clone()).unwrap_or_default();
    let route = match question(&test["body"], &models) {
        Ok(Some(question)) => decide(&question, provider, model, &test["credentials"], net)
            .await
            .unwrap_or(Value::Null),
        _ => Value::Null,
    };
    Outcome::Done {
        response: MediaResponse {
            status: 200,
            headers: Vec::new(),
            body: Payload::Bytes(nr_jsw::stringify(&route).into_bytes()),
        },
        usage: None,
    }
}

async fn run(test: &Value) -> Value {
    let net = Arc::new(Scripted {
        clock: AtomicU64::new(CLOCK_START),
        sent: Mutex::default(),
        answers: Mutex::new(
            test["upstream"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into(),
        ),
    });
    let account = Arc::new(Recorded(Mutex::default()));
    let mut credentials = test["credentials"].clone();
    let (provider, model) = (
        test["provider"].as_str().unwrap_or(""),
        test["model"].as_str().unwrap_or(""),
    );
    let outcome = match test["kind"].as_str() {
        Some("embeddings") => {
            nr_media::embeddings::handle(
                &test["body"],
                provider,
                model,
                &mut credentials,
                &*net,
                &*account,
            )
            .await
        }
        Some("images") => {
            let call = nr_media::images::ImageCall {
                body: &test["body"],
                provider,
                model,
                stream_to_client: test["streamToClient"] == true,
                binary_output: test["binaryOutput"] == true,
            };
            nr_media::images::handle(call, &mut credentials, &net, &account).await
        }
        Some("speech") => {
            let format = test["body"]["response_format"].as_str().unwrap_or("mp3");
            let tokens = nr_media::speech::SpeechTokens::default();
            let input = &test["body"]["input"];
            nr_media::speech::handle(input, provider, model, format, &*net, &tokens).await
        }
        Some("transcription") => transcribe(test, &net).await,
        Some("router") => Ok(route(test, provider, model, &net).await),
        other => Err(Thrown {
            name: "Error".to_owned(),
            message: format!("NOT_PORTED {other:?}"),
        }),
    };
    let thrown = |name: &str, message: &str| json!({"thrown": {"name": name, "message": message}});
    let answer = match outcome {
        Ok(Outcome::Done { response, usage }) => {
            row(true, response, Value::Null, usage.unwrap_or(Value::Null)).await
        }
        Ok(Outcome::Failed {
            error, response, ..
        }) => row(false, response, json!(error), Value::Null).await,
        Err(error) => Ok(thrown(&error.name, &error.message)),
    };
    let answer = answer.unwrap_or_else(|error| thrown(&error.name, &error.message));
    json!({
        "id": test["id"],
        "sent": net.sent.lock().map(|rows| rows.clone()).unwrap_or_default(),
        "rows": account.0.lock().map(|rows| rows.clone()).unwrap_or_default(),
        "answer": answer,
        "unused": net.answers.lock().map_or(0, |all| all.len()),
    })
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(input), Some(output)) = (args.next(), args.next()) else {
        return Err("usage: media_probe <cases.json> <out.jsonl>".into());
    };
    let cases: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(input)?)?;
    let mut lines = String::new();
    for test in &cases {
        lines.push_str(&nr_jsw::stringify(&run(test).await));
        lines.push('\n');
    }
    std::fs::write(output, lines)?;
    Ok(())
}
