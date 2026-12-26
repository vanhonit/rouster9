//! `POST /v1/audio/speech` (src/sse/handlers/tts.js) for the services that need no account:
//! Microsoft Edge, Google Translate and the voices of this Mac.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use std::time::Duration;

use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use nr_media::outcome::Outcome;
use nr_media::speech::{SpeechTokens, read_input, respond};
use serde_json::Value;

use super::super::nr_chat_handler::uuid_v4;
use super::super::nr_console_log as console;
use super::super::nr_programs as programs;
use super::combo::{Kind, serve};
use super::{Caller, LiveNet, Stop, answer, error, thrown};

static TOKENS: LazyLock<SpeechTokens> = LazyLock::new(SpeechTokens::default);
/// The original waits for ever.
const PROGRAM_LIMIT: Duration = Duration::from_secs(300);

/// `handleTts`.
pub(super) async fn speak(caller: &Caller, bytes: &[u8]) -> Result<Response, Stop> {
    let Ok(body) = serde_json::from_slice::<Value>(bytes) else {
        return Ok(error(400, "Invalid JSON body"));
    };
    if body.is_null() {
        return Err(Stop::Failed("the request body is null".to_owned()));
    }
    let asked = caller.query("response_format").unwrap_or_default();
    let format = if asked.is_empty() {
        body["response_format"].as_str().unwrap_or("mp3")
    } else {
        &asked
    };
    caller.check_key().await?;
    if !nr_jsw::truthy(&body["model"]) {
        return Ok(error(400, "Missing model"));
    }
    if !nr_jsw::truthy(&body["input"]) {
        return Ok(error(400, "Missing required field: input"));
    }
    let Some(requested) = body["model"].as_str() else {
        return Err(Stop::Failed("the model is not text".to_owned()));
    };
    serve(caller, &body, requested, &Kind::Speech(format)).await
}

/// `handleSingleModelTts` once the provider is known.
pub(super) async fn single(
    body: &Value,
    provider: &str,
    model: &str,
    format: &str,
) -> Result<Response, Stop> {
    console::info("ROUTING", &format!("Provider: {provider}, Voice: {model}"));
    let input = &body["input"];
    let outcome = if provider == "local-device" {
        match read_input(input).map_err(thrown)? {
            Ok(text) => match on_this_device(text.to_owned(), model.to_owned()).await {
                Ok(audio) => respond(&STANDARD.encode(audio), "mp3", format),
                Err(reason) => return Ok(error(502, &reason)),
            },
            Err(refusal) => refusal,
        }
    } else {
        let net = LiveNet::new()?;
        nr_media::speech::handle(input, provider, model, format, &net, &TOKENS)
            .await
            .map_err(thrown)?
    };
    Ok(match outcome {
        Outcome::Done { response, .. } => answer(response),
        Outcome::Failed { status, error, .. } => super::error(i64::from(status), &error),
    })
}

async fn on_this_device(text: String, voice: String) -> Result<Vec<u8>, String> {
    tokio::task::spawn_blocking(move || {
        let folder = Folder::new("tts").map_err(|_| "No folder for the sound could be made")?;
        record(&folder.0, &text, &voice)
    })
    .await
    .unwrap_or_else(|_| Err("Speaking failed".to_owned()))
}

/// A private folder for one sound, removed also after a failure.
pub(super) struct Folder(pub(super) PathBuf);

impl Folder {
    pub(super) fn new(kind: &str) -> std::io::Result<Self> {
        let path = std::env::temp_dir().join(format!("{kind}-{}", uuid_v4()));
        programs::private_folder(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `synthesizeMacOrWin`: `say`, then `ffmpeg`.
fn record(folder: &Path, text: &str, voice: &str) -> Result<Vec<u8>, String> {
    let (spoken, mp3) = (folder.join("out.aiff"), folder.join("out.mp3"));
    let mut say = program("say")?;
    if !voice.is_empty() {
        say.args(["-v", voice]);
    }
    // Without `--` a text like "-f/path/to/file" is an option, and `say` reads that file aloud to
    // whoever sent the text. The original has this hole.
    say.arg("-o").arg(&spoken).args(["--", text]);
    run(say, "say")?;
    let mut convert = program("ffmpeg")?;
    convert.arg("-y").arg("-i").arg(&spoken);
    convert.args(["-codec:a", "libmp3lame", "-qscale:a", "4"]);
    convert.arg(&mp3);
    run(convert, "ffmpeg")?;
    std::fs::read(&mp3).map_err(|_| "The recording could not be read".to_owned())
}

fn program(name: &str) -> Result<Command, String> {
    let path = programs::find(name);
    let path = path.ok_or_else(|| format!("The program `{name}` is not installed"))?;
    Ok(programs::command(&path))
}

fn run(mut command: Command, name: &str) -> Result<(), String> {
    let failed = || format!("The program `{name}` failed");
    let mut child = command.spawn().map_err(|_| failed())?;
    let status = programs::wait(&mut child, PROGRAM_LIMIT);
    let done = status.is_some_and(|status| status.success());
    done.then_some(()).ok_or_else(failed)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    /// As an option this text names a file that is not there, and `say` would fail.
    #[tokio::test]
    #[ignore = "speaks with `say` and needs `ffmpeg`"]
    async fn a_text_is_never_an_option_of_say() {
        let text = "-f/nowhere/secret.txt".to_owned();
        let audio = on_this_device(text, String::new()).await.unwrap();
        assert!(audio.len() > 1000);
    }
}
