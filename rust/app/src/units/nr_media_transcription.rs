//! `POST /v1/audio/transcriptions` (src/sse/handlers/stt.js) for Codex accounts.
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use axum::response::Response;
use nr_media::errors::create_error_result;
use nr_media::net::{Account as _, Part};
use nr_media::outcome::{Outcome, Thrown};
use nr_media::transcription::{self, FAILED};
use serde_json::{Value, json};
use tokio::runtime::Handle;
use tokio::sync::Semaphore;

use super::super::nr_chat_handler::{LiveRefreshClients, has_own_proxy};
use super::super::nr_programs as programs;
use super::speech::Folder;
use super::{
    Caller, LiveAccount, LiveNet, Stop, Work, error, now_ms, on_db, thrown, with_accounts,
};

/// Transcriptions at the same time.
static SLOTS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(2)));
const LIMIT: Duration = Duration::from_secs(60);
const DECODE_LIMIT: Duration = Duration::from_secs(15);

/// `handleStt`.
pub(super) async fn transcribe(caller: &Caller, bytes: &[u8]) -> Result<Response, Stop> {
    let kind = caller.headers["content-type"].as_str().unwrap_or("");
    let Some(form) = read_form(kind, bytes).await else {
        return Ok(error(400, "Invalid multipart form data"));
    };
    caller.check_key().await?;
    if !transcription::is_given(&form, "model") {
        return Ok(error(400, "Missing model"));
    }
    if !transcription::is_given(&form, "file") {
        return Ok(error(400, "Missing required field: file"));
    }
    let Some(Part::Text { value: asked, .. }) = transcription::field(&form, "model") else {
        return Err(Stop::Failed("the model is not text".to_owned()));
    };
    let name = asked.clone();
    let info = on_db(&caller.database, move |db| {
        nr_chat_seams::get_model_info(db, &name)
    })
    .await?;
    if info["provider"] == "codex" && info["model"] != "transcribe" {
        return Ok(error(400, "Use model cx/transcribe for Codex STT"));
    }
    let (provider, model) = caller.resolve(asked).await?;
    if provider != "codex" {
        return not_codex(&provider);
    }
    let work = Work::Transcription(&form);
    with_accounts(caller, &work, &Value::Null, &provider, &model).await
}

fn not_codex(provider: &str) -> Result<Response, Stop> {
    let kinds = nr_media::data::provider(provider)["serviceKinds"].as_array();
    let listed = kinds.is_some_and(|kinds| kinds.iter().any(|kind| kind == "stt"));
    if listed || !nr_media::data::config(provider, "sttConfig").is_null() {
        return Err(gap(&format!("transcription {provider}")));
    }
    let message = format!("Provider '{provider}' does not support STT");
    Ok(error(400, &message))
}

fn gap(what: &str) -> Stop {
    thrown(Thrown {
        name: "Error".to_owned(),
        message: format!("NOT_PORTED {what}"),
    })
}

/// `request.formData()`, `None` when it rejects.
async fn read_form(kind: &str, bytes: &[u8]) -> Option<Vec<Part>> {
    let boundary = multer::parse_boundary(kind).ok()?;
    let body = axum::body::Bytes::copy_from_slice(bytes);
    let body = futures_util::stream::iter([Ok::<_, std::convert::Infallible>(body)]);
    let mut fields = multer::Multipart::new(body, boundary);
    let mut form = Vec::new();
    while let Some(field) = fields.next_field().await.ok()? {
        let name = field.name()?.to_owned();
        let file_name = field.file_name().map(str::to_owned);
        let content_type = field.content_type().map(ToString::to_string);
        let bytes = field.bytes().await.ok()?;
        form.push(match file_name {
            Some(file_name) => Part::File {
                name,
                file_name,
                content_type: content_type.unwrap_or_default(),
                bytes: bytes.to_vec(),
            },
            None => Part::Text {
                name,
                value: String::from_utf8_lossy(&bytes).into_owned(),
            },
        });
    }
    Some(form)
}

/// One account: a login that is refused is renewed once.
pub(super) async fn run(
    form: &[Part],
    used: &mut Value,
    net: &LiveNet,
    account: &LiveAccount,
) -> Result<Outcome, Stop> {
    // The original sends through that proxy. Going out directly would show the user's address.
    // The selected account hides its settings; `_connection` is the account as stored.
    if has_own_proxy(&used["_connection"]["providerSpecificData"]) {
        return Err(gap("transcription through an account's own proxy"));
    }
    let mut outcome = attempt(form, used, net).await;
    let refused = matches!(outcome, Outcome::Failed { status: 401, .. });
    if refused && nr_jsw::truthy(&used["refreshToken"]) {
        let (provider, old) = (account.provider.clone(), used.clone());
        let handle = Handle::current();
        let renewed = on_db(&account.database, move |db| {
            nr_chat_seams::check_and_refresh_token(
                db,
                &mut LiveRefreshClients(handle),
                &provider,
                &old,
                &json!({"force": true}),
                now_ms(),
            )
        })
        .await;
        let Ok(renewed) = renewed else {
            return Err(error(502, "STT credential or transport failure").into());
        };
        if renewed["accessToken"] != used["accessToken"] {
            *used = renewed;
            outcome = attempt(form, used, net).await;
        }
    }
    if matches!(outcome, Outcome::Done { .. }) {
        account.succeeded().await;
    }
    Ok(outcome)
}

/// `transcribeCodex`.
async fn attempt(form: &[Part], credentials: &Value, net: &LiveNet) -> Outcome {
    let work = async {
        let checked = match transcription::check(form, credentials) {
            Ok(checked) => checked,
            Err((status, message)) => return create_error_result(status, &message),
        };
        let Ok(slot) = Arc::clone(&SLOTS).try_acquire_owned() else {
            return create_error_result(503, "Transcription capacity reached");
        };
        let audio = checked.audio.to_vec();
        // The slot goes along: `ffmpeg` may outlive a client that went away.
        let decoded = tokio::task::spawn_blocking(move || (decode(&audio), slot)).await;
        let Ok((decoded, _slot)) = decoded else {
            return create_error_result(502, FAILED);
        };
        let wav = match decoded {
            Ok(pcm) => transcription::wav(pcm),
            Err((status, message)) => return create_error_result(status, message),
        };
        match wav {
            Ok(wav) => transcription::send(&checked, &wav, net).await,
            Err((status, message)) => create_error_result(status, &message),
        }
    };
    tokio::time::timeout(LIMIT, work)
        .await
        .unwrap_or_else(|_| create_error_result(504, FAILED))
}

/// `decodePcmAudio`; `Ok(None)` when `ffmpeg` cannot read the sound.
fn decode(audio: &[u8]) -> Result<Option<Vec<u8>>, (u16, &'static str)> {
    let failed = |_| (502, FAILED);
    let folder = Folder::new("stt").map_err(failed)?;
    let (input, output) = (folder.0.join("input"), folder.0.join("output"));
    std::fs::write(&input, audio).map_err(failed)?;
    let ffmpeg = programs::find("ffmpeg").ok_or((503, "ffmpeg is required for transcription"))?;
    let mut command = programs::command(&ffmpeg);
    command.args(transcription::decode_arguments(&input, &output));
    let child = command.spawn();
    let mut child = child.map_err(|_| (504, "Audio conversion timed out"))?;
    let status = programs::wait(&mut child, DECODE_LIMIT);
    if !status.is_some_and(|status| status.success()) {
        return Ok(None);
    }
    Ok(std::fs::read(&output).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No request leaves: the only account is refused first.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_account_with_its_own_proxy_is_not_used() {
        for proxy in [
            json!({"connectionProxyEnabled": true, "connectionProxyUrl": "http://127.0.0.1:9"}),
            json!({"proxyPoolId": "pool"}),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let dir = temp.path().to_string_lossy().into_owned();
            let db = Arc::new(crate::db::Database::start_in(Some(dir)).unwrap());
            let mut specific = proxy;
            specific["chatgptAccountId"] = json!("account");
            let account = json!({"provider": "codex", "authType": "oauth", "name": "a",
                "accessToken": "fake", "isActive": true, "providerSpecificData": specific});
            let open = json!({"requireApiKey": false});
            for (name, value) in [
                ("createProviderConnection", account),
                ("updateSettings", open),
            ] {
                db.call(name, &[value]).unwrap().unwrap();
            }
            let path = "/v1/audio/transcriptions".to_owned();
            let headers = json!({"content-type": "multipart/form-data; boundary=b"});
            let url = format!("http://127.0.0.1:20440{path}");
            let caller = Caller::new(db, headers, url, path);
            let part = |name: &str, value: &str| {
                format!("--b\r\ncontent-disposition: form-data; name={name}\r\n\r\n{value}\r\n")
            };
            let model = part("\"model\"", "cx/transcribe");
            let file = part("\"file\"; filename=\"a\"", "x");
            let body = format!("{model}{file}--b--\r\n");
            let answer = super::super::finish(transcribe(&caller, body.as_bytes()).await);
            assert_eq!(answer.status(), 501, "{specific}");
        }
    }

    #[tokio::test]
    async fn a_form_keeps_files_and_texts_apart() {
        let body = b"--b\r\ncontent-disposition: form-data; name=\"model\"\r\n\r\ncx/x\r\n--b\r\ncontent-disposition: form-data; name=\"file\"; filename=\"a.wav\"\r\n\r\n\xff\x00\r\n--b--\r\n";
        let form = read_form("multipart/form-data; boundary=b", body).await;
        let form = form.unwrap();
        assert!(matches!(&form[0], Part::Text { value, .. } if value == "cx/x"));
        assert!(matches!(&form[1], Part::File { bytes, .. } if bytes == b"\xff\x00"));
        assert!(read_form("application/json", body).await.is_none());
        let cut = &body[..body.len() - 8];
        let kind = "multipart/form-data; boundary=b";
        assert!(read_form(kind, cut).await.is_none());
    }
}
