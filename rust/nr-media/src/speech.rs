//! Port of `open-sse/handlers/ttsCore.js` with the two services that need no account: Microsoft
//! Edge (`ttsProviders/edgeTts.js`) and Google Translate (`ttsProviders/googleTts.js`). The voices
//! of this machine run programs, so they live in the app and come back through [`respond`].

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use nr_jsw::{is_undefined, parse, stringify, trim, truthy};
use regex::Regex;
use serde_json::{Value, json};

use crate::errors::{client_headers, create_error_result};
use crate::images::decode_base64_lenient;
use crate::net::{Body, FetchError, Net, Reply, Request};
use crate::outcome::{MediaResponse, Outcome, Payload, Thrown};

pub(crate) const UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/146.0.0.0 Safari/537.36";
const EDGE_REFRESH_MS: f64 = 5.0 * 60.0 * 1000.0;
const GOOGLE_REFRESH_MS: f64 = 11.0 * 60.0 * 1000.0;
const DEFAULT_EDGE_VOICE: &str = "vi-VN-HoaiMyNeural";
const EDGE_MIN_BYTES: usize = 1024;
const GOOGLE_MIN_LENGTH: usize = 100;
const GOOGLE_RPC: &str = "jQ1olc";

static BING_TOKEN: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"params_AbusePreventionHelper\s*=\s*\[([^,]+),([^,]+),").ok());

#[derive(Clone)]
struct EdgeToken {
    key: String,
    token: String,
    cookie: String,
}

#[derive(Clone)]
struct GoogleToken {
    sid: String,
    build: String,
}

/// The tokens read from the two web pages, kept between requests with the time they were read.
#[derive(Default)]
pub struct SpeechTokens {
    edge: Mutex<Option<(EdgeToken, f64)>>,
    google: Mutex<Option<(GoogleToken, f64)>>,
    google_requests: AtomicU64,
}

fn fresh<T: Clone>(slot: &Mutex<Option<(T, f64)>>, now: f64, ttl: f64) -> Option<T> {
    let kept = slot.lock().unwrap_or_else(PoisonError::into_inner);
    kept.as_ref()
        .filter(|(_, at)| now - at < ttl)
        .map(|(token, _)| token.clone())
}

fn keep<T>(slot: &Mutex<Option<(T, f64)>>, value: Option<(T, f64)>) {
    *slot.lock().unwrap_or_else(PoisonError::into_inner) = value;
}

/// `handleTtsCore`. `response_format` is `"json"` for base64 in JSON, anything else for the audio.
pub async fn handle<N: Net>(
    input: &Value,
    provider: &str,
    model: &str,
    response_format: &str,
    net: &N,
    tokens: &SpeechTokens,
) -> Result<Outcome, Thrown> {
    let text = match read_input(input)? {
        Ok(text) => text,
        Err(refusal) => return Ok(refusal),
    };
    let audio = match provider {
        "edge-tts" => edge(text, model, net, &tokens.edge).await,
        "google-tts" => google(text, model, net, tokens).await,
        _ if crate::data::config(provider, "ttsConfig").is_null() => {
            let message = format!("Provider '{provider}' does not support TTS via this route.");
            return Ok(create_error_result(400, &message));
        }
        _ => {
            return Err(Thrown {
                name: "Error".to_owned(),
                message: format!("NOT_PORTED speech {provider}"),
            });
        }
    };
    Ok(match audio {
        Ok(audio) => respond(&audio, "mp3", response_format),
        Err(message) => create_error_result(502, &message),
    })
}

/// `input?.trim()`: the text to speak, or the refusal of an empty one.
pub fn read_input(input: &Value) -> Result<Result<&str, Outcome>, Thrown> {
    let text = match input {
        Value::String(text) => trim(text),
        value if value.is_null() || is_undefined(value) => "",
        _ => {
            return Err(Thrown {
                name: "TypeError".to_owned(),
                message: "input?.trim is not a function".to_owned(),
            });
        }
    };
    if text.is_empty() {
        let refusal = create_error_result(400, "Missing required field: input");
        return Ok(Err(refusal));
    }
    Ok(Ok(text))
}

/// `createTtsResponse`.
pub fn respond(audio: &str, format: &str, response_format: &str) -> Outcome {
    let (headers, body) = if response_format == "json" {
        let body = stringify(&json!({"audio": audio, "format": format}));
        (client_headers(), body.into_bytes())
    } else {
        let bytes = decode_base64_lenient(audio);
        let headers = [
            ("access-control-allow-origin", "*".to_owned()),
            ("content-length", bytes.len().to_string()),
            ("content-type", format!("audio/{format}")),
        ];
        let headers = headers.map(|(name, value)| (name.to_owned(), value));
        (headers.to_vec(), bytes)
    };
    Outcome::Done {
        response: MediaResponse {
            status: 200,
            headers,
            body: Payload::Bytes(body),
        },
        usage: None,
    }
}

fn message(error: FetchError) -> String {
    error.message
}

fn headers(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

fn page(url: &str, headers: Vec<(String, String)>) -> Request {
    Request {
        method: "GET",
        url: url.to_owned(),
        headers,
        body: Body::None,
        timeout_ms: None,
        refuse_redirects: false,
        public_only: false,
    }
}

/// `new URLSearchParams(pairs).toString()`.
pub(crate) fn form(pairs: &[(&str, &str)]) -> String {
    let mut out = String::new();
    for (name, value) in pairs {
        if !out.is_empty() {
            out.push('&');
        }
        encode(name, &mut out);
        out.push('=');
        encode(value, &mut out);
    }
    out
}

fn encode(text: &str, out: &mut String) {
    for byte in text.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                out.push(char::from(byte));
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
}

/// `getToken` of edgeTts.js: the abuse token and the cookies of the Bing translator page.
async fn edge_token<N: Net>(
    net: &N,
    slot: &Mutex<Option<(EdgeToken, f64)>>,
) -> Result<EdgeToken, String> {
    let now = net.now_ms();
    if let Some(token) = fresh(slot, now, EDGE_REFRESH_MS) {
        return Ok(token);
    }
    let wanted = headers(&[
        ("User-Agent", UA),
        ("Accept-Language", "vi,en-US;q=0.9,en;q=0.8"),
    ]);
    let request = page("https://www.bing.com/translator", wanted);
    let mut reply = net.fetch(request).await.map_err(message)?;
    if !reply.ok() {
        return Err(format!("Bing translator fetch failed: {}", reply.status));
    }
    let cookies = reply
        .headers
        .iter()
        .filter(|(name, _)| name == "set-cookie");
    let cookies: Vec<&str> = cookies
        .map(|(_, value)| value.split(';').next().unwrap_or(""))
        .collect();
    let cookie = cookies.join("; ");
    let html = reply.text().await.map_err(message)?;
    let found = BING_TOKEN.as_ref().and_then(|regex| regex.captures(&html));
    let found = found.ok_or("Failed to parse Bing token")?;
    let token = EdgeToken {
        key: found[1].to_owned(),
        token: found[2].replace('"', ""),
        cookie,
    };
    keep(slot, Some((token.clone(), now)));
    Ok(token)
}

/// `ttsRequest`.
async fn edge_request<N: Net>(
    net: &N,
    text: &str,
    voice: &str,
    token: &EdgeToken,
) -> Result<Reply, String> {
    let lang = voice.split('-').take(2).collect::<Vec<_>>().join("-");
    // "Female" contains "male" too; the original has it so, and the voice name decides anyway.
    let gender = if voice.to_lowercase().contains("male") {
        "Male"
    } else {
        "Female"
    };
    let ssml = format!(
        "<speak version='1.0' xml:lang='{lang}'><voice xml:lang='{lang}' xml:gender='{gender}' name='{voice}'><prosody rate='0.00%'>{text}</prosody></voice></speak>"
    );
    let body = form(&[
        ("ssml", &ssml),
        ("token", &token.token),
        ("key", &token.key),
    ]);
    let mut wanted = headers(&[
        ("Content-Type", "application/x-www-form-urlencoded"),
        ("Accept", "*/*"),
        ("Origin", "https://www.bing.com"),
        ("Referer", "https://www.bing.com/translator"),
        ("User-Agent", UA),
    ]);
    if !token.cookie.is_empty() {
        wanted.push(("Cookie".to_owned(), token.cookie.clone()));
    }
    let url = "https://www.bing.com/tfettts?isVertical=1&&IG=1&IID=translator.5023&SFX=1";
    let request = Request::post(url.to_owned(), wanted, body);
    net.fetch(request).await.map_err(message)
}

/// `synthesize` of edgeTts.js; a refused token is renewed once.
async fn edge<N: Net>(
    text: &str,
    model: &str,
    net: &N,
    slot: &Mutex<Option<(EdgeToken, f64)>>,
) -> Result<String, String> {
    let voice = if model.is_empty() {
        DEFAULT_EDGE_VOICE
    } else {
        model
    };
    let token = edge_token(net, slot).await?;
    let mut reply = edge_request(net, text, voice, &token).await?;
    if reply.status == 429 || reply.status == 403 {
        keep(slot, None);
        let token = edge_token(net, slot).await?;
        reply = edge_request(net, text, voice, &token).await?;
    }
    if !reply.ok() {
        let body = reply.text().await.unwrap_or_default();
        let detail = if body.is_empty() {
            body
        } else {
            format!(" - {body}")
        };
        return Err(format!("Bing TTS failed: {}{detail}", reply.status));
    }
    let bytes = reply.bytes().await.map_err(message)?;
    if bytes.len() < EDGE_MIN_BYTES {
        return Err("Bing TTS returned empty audio".to_owned());
    }
    Ok(STANDARD.encode(bytes))
}

/// `html.match(/"name":"(.*?)"/)?.[1]`; `.` does not match a line end.
fn page_value<'a>(html: &'a str, name: &str) -> Option<&'a str> {
    let start = format!("\"{name}\":\"");
    let found = html.match_indices(&start).find_map(|(at, _)| {
        let value = html[at + start.len()..].split('"').next()?;
        let closed = at + start.len() + value.len() < html.len();
        let one_line = !value.contains(['\n', '\r', '\u{2028}', '\u{2029}']);
        (closed && one_line).then_some(value)
    });
    found.filter(|value| !value.is_empty())
}

/// `getToken` of googleTts.js.
async fn google_token<N: Net>(net: &N, tokens: &SpeechTokens) -> Result<GoogleToken, String> {
    let now = net.now_ms();
    if let Some(token) = fresh(&tokens.google, now, GOOGLE_REFRESH_MS) {
        return Ok(token);
    }
    let request = page(
        "https://translate.google.com/",
        headers(&[("User-Agent", UA)]),
    );
    let mut reply = net.fetch(request).await.map_err(message)?;
    if !reply.ok() {
        return Err(format!("Google translate fetch failed: {}", reply.status));
    }
    let html = reply.text().await.map_err(message)?;
    let found = page_value(&html, "FdrFJe").zip(page_value(&html, "cfb2h"));
    let (sid, build) = found.ok_or("Failed to parse Google token")?;
    let token = GoogleToken {
        sid: sid.to_owned(),
        build: build.to_owned(),
    };
    keep(&tokens.google, Some((token.clone(), now)));
    Ok(token)
}

/// The characters the original replaces by a space.
fn unspoken(character: char) -> bool {
    "@^*()\\/-_+=><\"'\u{201c}\u{201d}\u{3010}\u{3011}".contains(character)
}

/// `Math.floor(1000 + Math.random() * 9000)`.
fn four_digits(net: &impl Net) -> u64 {
    let id = net.uuid();
    let random = u64::from_str_radix(id.get(..8).unwrap_or("0"), 16).unwrap_or(0);
    1000 + random % 9000
}

/// `synthesize` of googleTts.js; `model` is the language.
async fn google<N: Net>(
    text: &str,
    model: &str,
    net: &N,
    tokens: &SpeechTokens,
) -> Result<String, String> {
    let lang = if model.is_empty() { "en" } else { model };
    let token = google_token(net, tokens).await?;
    let clean = text.replace(unspoken, " ").replace(", ", ". ");
    let turn = tokens.google_requests.fetch_add(1, Ordering::Relaxed) + 1;
    let request_id = (turn * 100_000 + four_digits(net)).to_string();
    let query = form(&[
        ("rpcids", GOOGLE_RPC),
        ("f.sid", &token.sid),
        ("bl", &token.build),
        ("hl", lang),
        ("soc-app", "1"),
        ("soc-platform", "1"),
        ("soc-device", "1"),
        ("_reqid", &request_id),
        ("rt", "c"),
    ]);
    let payload = stringify(&json!([clean, lang, null, "undefined", [0]]));
    let call = stringify(&json!([[[GOOGLE_RPC, payload, null, "generic"]]]));
    let wanted = headers(&[
        ("Content-Type", "application/x-www-form-urlencoded"),
        ("Referer", "https://translate.google.com/"),
    ]);
    let url =
        format!("https://translate.google.com/_/TranslateWebserverUi/data/batchexecute?{query}");
    let request = Request::post(url, wanted, form(&[("f.req", &call)]));
    let mut reply = net.fetch(request).await.map_err(message)?;
    if !reply.ok() {
        return Err(format!("Google TTS failed: {}", reply.status));
    }
    let data = reply.text().await.map_err(message)?;
    let answer = data.split('\n').nth(3).and_then(parse);
    let inner = answer.and_then(|rows| rows[0][2].as_str().and_then(parse));
    // The original answers the text of a JSON error here.
    let inner = inner.filter(Value::is_array);
    let inner = inner.ok_or("Google TTS gave an answer that cannot be read")?;
    match &inner[0] {
        Value::String(audio) if truthy(&inner[0]) && audio.len() >= GOOGLE_MIN_LENGTH => {
            Ok(audio.clone())
        }
        _ => Err("Google TTS returned empty audio".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// Answers in order; the clock stands where the test puts it.
    #[derive(Default)]
    struct FakeNet {
        answers: Mutex<VecDeque<(u16, String)>>,
        asked: Mutex<Vec<String>>,
        now: Mutex<f64>,
    }

    impl Net for FakeNet {
        async fn fetch(&self, request: Request) -> Result<Reply, FetchError> {
            let path = request.url.split('?').next().unwrap().to_owned();
            self.asked.lock().unwrap().push(path);
            let (status, body) = self.answers.lock().unwrap().pop_front().unwrap();
            Ok(Reply {
                status,
                headers: Vec::new(),
                body: Box::pin(futures_util::stream::iter([Ok(body.into_bytes())])),
            })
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
            *self.now.lock().unwrap()
        }
        fn uuid(&self) -> String {
            "ffffffff-0000-4000-8000-000000000000".to_owned()
        }
    }

    #[tokio::test]
    async fn a_token_is_kept_for_five_minutes() {
        let page = || (200, "params_AbusePreventionHelper = [1,\"t\",2]".to_owned());
        let audio = || (200, "a".repeat(EDGE_MIN_BYTES));
        let net = FakeNet::default();
        *net.answers.lock().unwrap() = [page(), audio(), audio(), page(), audio()].into();
        let tokens = SpeechTokens::default();
        for now in [0.0, EDGE_REFRESH_MS - 1.0, EDGE_REFRESH_MS] {
            *net.now.lock().unwrap() = now;
            let spoken = handle(&json!("hi"), "edge-tts", "", "mp3", &net, &tokens).await;
            assert!(matches!(spoken, Ok(Outcome::Done { .. })));
        }
        let (page, speak) = (
            "https://www.bing.com/translator",
            "https://www.bing.com/tfettts",
        );
        assert_eq!(
            *net.asked.lock().unwrap(),
            [page, speak, speak, page, speak]
        );
    }

    #[test]
    fn a_page_value_ends_on_its_line() {
        assert_eq!(page_value("{\"a\":\"1\",\"b\":\"2\"}", "b"), Some("2"));
        assert_eq!(page_value("\"a\":\"x\ny\" \"a\":\"z\"", "a"), Some("z"));
        assert_eq!(page_value("\"a\":\"open", "a"), None);
        assert_eq!(page_value("\"a\":\"\"", "a"), None);
    }

    #[tokio::test]
    async fn text_that_is_not_text_is_an_error() {
        let (net, tokens) = (FakeNet::default(), SpeechTokens::default());
        let spoken = handle(&json!(5), "edge-tts", "", "mp3", &net, &tokens).await;
        assert!(spoken.is_err_and(|error| error.name == "TypeError"));
    }
}
