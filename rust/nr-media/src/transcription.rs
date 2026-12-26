//! Port of `open-sse/handlers/codexStt.js` and `codexSttAudio.js`: ChatGPT's transcription for an
//! OAuth account. `ffmpeg` is run by the caller: [`check`], decode with [`decode_arguments`],
//! [`wav`], then [`send`].

use std::ffi::OsString;
use std::path::Path;

use futures_util::StreamExt as _;
use nr_jsw::{parse, stringify, truthy};
use serde_json::{Value, json};

use crate::errors::create_error_result;
use crate::net::{Body, Net, Part, Reply, Request};
use crate::outcome::{MediaResponse, Outcome, Payload};

pub const FAILED: &str = "Codex transcription failed";
const MAX_AUDIO_BYTES: usize = 25 * 1024 * 1024;
const MAX_AUDIO_SECONDS: usize = 120;
const SAMPLE_RATE: usize = 24_000;
const MAX_ANSWER_BYTES: usize = 1024 * 1024;
const MAX_TEXT_LENGTH: usize = 250_000;
const FIELDS: [&str; 6] = [
    "model",
    "file",
    "response_format",
    "language",
    "prompt",
    "temperature",
];

/// Status and message of an answer to the client.
pub type Refusal = (u16, String);

/// A request that may be sent.
pub struct Checked<'a> {
    pub audio: &'a [u8],
    token: &'a str,
    account: &'a str,
    as_text: bool,
}

fn name_of(part: &Part) -> &str {
    match part {
        Part::Text { name, .. } | Part::File { name, .. } => name,
    }
}

/// `formData.get(name)`.
pub fn field<'a>(form: &'a [Part], name: &str) -> Option<&'a Part> {
    form.iter().find(|part| name_of(part) == name)
}

/// `Boolean(formData.get(name))`: a file always counts, a text when it is not empty.
pub fn is_given(form: &[Part], name: &str) -> bool {
    match field(form, name) {
        Some(Part::Text { value, .. }) => !value.is_empty(),
        Some(Part::File { .. }) => true,
        None => false,
    }
}

fn is_visible_ascii(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
}

/// The access token and the account id, `None` for anything but a usable OAuth login.
fn login(credentials: &Value) -> Option<(&str, &str)> {
    let token = credentials["accessToken"].as_str()?;
    let specific = &credentials["providerSpecificData"];
    let ids = ["workspaceId", "chatgptAccountId", "accountId"];
    let account = ids.iter().map(|name| &specific[*name]);
    let account = account.into_iter().find(|id| truthy(id))?.as_str()?;
    let usable = credentials["authType"] == "oauth"
        && is_visible_ascii(token)
        && is_visible_ascii(account)
        && account.len() <= 256;
    usable.then_some((token, account))
}

/// Everything the original refuses before it starts to work.
pub fn check<'a>(form: &'a [Part], credentials: &'a Value) -> Result<Checked<'a>, Refusal> {
    let refuse = |status, message: &str| Err((status, message.to_owned()));
    if !is_given(form, "file") {
        return refuse(400, "Missing required field: file");
    }
    let Some((token, account)) = login(credentials) else {
        return refuse(401, "A valid Codex OAuth account is required");
    };
    let known_once = |part: &Part| {
        let name = name_of(part);
        FIELDS.contains(&name) && form.iter().filter(|other| name_of(other) == name).count() == 1
    };
    if !form.iter().all(known_once) {
        return refuse(400, "Unsupported or duplicate form field");
    }
    let as_text = match field(form, "response_format") {
        None => false,
        Some(Part::Text { value, .. }) if value.is_empty() || value == "json" => false,
        Some(Part::Text { value, .. }) if value == "text" => true,
        Some(_) => {
            return refuse(400, "Only json and text response formats are supported");
        }
    };
    for name in ["language", "prompt", "temperature"] {
        if is_given(form, name) {
            let message = format!("{name} is not supported by Codex transcription");
            return refuse(400, &message);
        }
    }
    let audio = match field(form, "file") {
        Some(Part::File { bytes, .. }) if !bytes.is_empty() => bytes,
        _ => return refuse(400, "A non-empty audio file is required"),
    };
    if audio.len() > MAX_AUDIO_BYTES {
        return refuse(413, "Audio exceeds 25 MiB");
    }
    Ok(Checked {
        audio,
        token,
        account,
        as_text,
    })
}

/// The arguments of `ffmpeg`. The whitelists keep a crafted file from opening others: a playlist
/// could name any file of this machine.
pub fn decode_arguments(input: &Path, output: &Path) -> Vec<OsString> {
    let limit = format!("{MAX_AUDIO_SECONDS}.01");
    let rate = SAMPLE_RATE.to_string();
    let before = [
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-threads",
        "1",
        "-protocol_whitelist",
        "file,pipe",
        "-format_whitelist",
        "wav,mp3,mov,matroska,webm,ogg,flac,aac",
        "-i",
    ];
    let after = [
        "-map",
        "0:a:0",
        "-vn",
        "-t",
        &limit,
        "-threads",
        "1",
        "-ac",
        "1",
        "-ar",
        &rate,
        "-c:a",
        "pcm_s16le",
        "-f",
        "s16le",
        "-y",
    ];
    let mut all: Vec<OsString> = before.iter().map(OsString::from).collect();
    all.push(input.into());
    all.extend(after.iter().map(OsString::from));
    all.push(output.into());
    all
}

/// `convertAudio` once `ffmpeg` is done; `None` when it failed.
pub fn wav(pcm: Option<Vec<u8>>) -> Result<Vec<u8>, Refusal> {
    let pcm = pcm.unwrap_or_default();
    if pcm.len() > MAX_AUDIO_SECONDS * SAMPLE_RATE * 2 {
        let message = format!("Audio duration exceeds {MAX_AUDIO_SECONDS} seconds");
        return Err((400, message));
    }
    if pcm.is_empty() {
        return Err((400, "Invalid or unsupported audio".to_owned()));
    }
    // At most 120 seconds: every size below fits.
    let (size, rate) = (pcm.len() as u32, SAMPLE_RATE as u32);
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(size + 36).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&size.to_le_bytes());
    wav.extend_from_slice(&pcm);
    Ok(wav)
}

fn user_agent() -> String {
    let codex = nr_xlate_shared::providers_registry::provider("codex");
    let version = codex["cliVersion"].as_str().unwrap_or_default();
    format!("codex_cli_rs/{version}")
}

/// The request to ChatGPT and its answer. Only the converted sound is sent, never the client's
/// file name or its other fields.
pub async fn send<N: Net>(checked: &Checked<'_>, wav: &[u8], net: &N) -> Outcome {
    let boundary = format!("----9router-codex-{}", net.uuid());
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(wav);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let headers = [
        ("Authorization", format!("Bearer {}", checked.token)),
        ("ChatGPT-Account-Id", checked.account.to_owned()),
        ("User-Agent", user_agent()),
        (
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        ),
        ("Content-Length", body.len().to_string()),
    ];
    // A fixed address: a connection cannot send its login elsewhere.
    let url = crate::data::config("codex", "sttConfig")["baseUrl"].as_str();
    let request = Request {
        method: "POST",
        url: url.unwrap_or_default().to_owned(),
        headers: headers.map(|(name, value)| (name.to_owned(), value)).into(),
        body: Body::Bytes(body),
        timeout_ms: None,
        refuse_redirects: true,
        public_only: false,
    };
    let Ok(reply) = net.fetch(request).await else {
        return create_error_result(502, FAILED);
    };
    match read(reply).await {
        Ok(text) => respond(text, checked.as_text),
        Err((status, message)) => create_error_result(status, message),
    }
}

async fn read(mut reply: Reply) -> Result<String, (u16, &'static str)> {
    if !reply.ok() {
        let known = (400..=599).contains(&reply.status);
        return Err((if known { reply.status } else { 502 }, FAILED));
    }
    if matches!(reply.status, 204 | 205) {
        return Err((400, "Missing request body"));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = reply.body.next().await {
        bytes.extend(chunk.map_err(|_| (502, FAILED))?);
        if bytes.len() > MAX_ANSWER_BYTES {
            return Err((502, "Body exceeds size limit"));
        }
    }
    let data = parse(&String::from_utf8_lossy(&bytes));
    let text = data.as_ref().and_then(|data| data["text"].as_str());
    text.filter(|text| text.encode_utf16().count() <= MAX_TEXT_LENGTH)
        .map(str::to_owned)
        .ok_or((502, "Invalid transcription response"))
}

fn respond(text: String, as_text: bool) -> Outcome {
    let (kind, body) = if as_text {
        ("text/plain; charset=utf-8", text)
    } else {
        ("application/json", stringify(&json!({"text": text})))
    };
    let headers = [
        ("access-control-allow-origin", "*"),
        ("cache-control", "no-store"),
        ("content-type", kind),
    ];
    let headers = headers.map(|(name, value)| (name.to_owned(), value.to_owned()));
    Outcome::Done {
        response: MediaResponse {
            status: 200,
            headers: headers.to_vec(),
            body: Payload::Bytes(body.into_bytes()),
        },
        usage: None,
    }
}
