//! The voice list of `GET /v1/audio/voices` for the services without an account: `listTtsVoices`
//! (src/lib/ttsVoices.js) as src/app/api/v1/audio/voices/route.js shows it.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use crate::net::{Body, Net, Request};
use crate::speech::UA;

const EDGE_VOICES: &str = "https://speech.platform.bing.com/consumer/speech/synthesize/readaloud/voices/list?trustedclienttoken=6A5AA1D4EAFF4E9FB37E23D68491D6F4";

static SAY_LINE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(\S.*?)\s{2,}([a-z]{2}_[A-Z]{2})").ok());

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Voice {
    pub id: String,
    pub name: String,
    pub lang: String,
    pub gender: String,
}

/// `fetchEdgeTtsVoices`, with the names `listTtsVoices` gives them.
pub async fn edge<N: Net>(net: &N) -> Result<Vec<Voice>, String> {
    let request = Request {
        method: "GET",
        url: EDGE_VOICES.to_owned(),
        headers: vec![("User-Agent".to_owned(), UA.to_owned())],
        body: Body::None,
        timeout_ms: None,
        refuse_redirects: false,
        public_only: false,
    };
    let mut reply = net.fetch(request).await.map_err(|error| error.message)?;
    if !reply.ok() {
        return Err(format!("Edge TTS voices fetch failed: {}", reply.status));
    }
    let text = reply.text().await.map_err(|error| error.message)?;
    let rows = nr_jsw::parse(&text);
    let rows = rows.as_ref().and_then(Value::as_array);
    let voices = rows.and_then(|rows| rows.iter().map(edge_voice).collect());
    voices.ok_or_else(|| "Edge TTS voices cannot be read".to_owned())
}

fn edge_voice(row: &Value) -> Option<Voice> {
    let id = row["ShortName"].as_str()?;
    let name = row["FriendlyName"].as_str().filter(|name| !name.is_empty());
    let name = name.unwrap_or(id).replacen("Microsoft ", "", 1);
    Some(Voice {
        id: id.to_owned(),
        name: name.replace(" Online (Natural) - ", " ("),
        lang: row["Locale"].as_str()?.split('-').next()?.to_owned(),
        gender: row["Gender"].as_str().unwrap_or_default().to_owned(),
    })
}

/// `fetchVoicesMac`: the output of `say -v ?`.
pub fn of_this_mac(output: &str) -> Vec<Voice> {
    let lines = output.split('\n');
    let found = lines.filter_map(|line| SAY_LINE.as_ref()?.captures(line));
    found
        .map(|found| Voice {
            id: found[1].trim().to_owned(),
            name: found[1].trim().to_owned(),
            lang: found[2][..2].to_owned(),
            gender: String::new(),
        })
        .collect()
}

/// The `data` of the answer: one language, or all of them grouped in the order they appear.
pub fn list(voices: &[Voice], alias: &str, lang: Option<&str>) -> Value {
    let mut languages: Vec<&str> = Vec::new();
    match lang.filter(|lang| !lang.is_empty()) {
        Some(lang) => languages.push(lang),
        None => {
            for voice in voices {
                if !languages.contains(&voice.lang.as_str()) {
                    languages.push(&voice.lang);
                }
            }
        }
    }
    let mut rows = Vec::new();
    for lang in languages {
        for voice in voices.iter().filter(|voice| voice.lang == lang) {
            rows.push(
                json!({"id": voice.id, "name": voice.name, "lang": voice.lang,
                "gender": voice.gender, "model": format!("{alias}/{}", voice.id)}),
            );
        }
    }
    Value::Array(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lines_of_say_become_voices() {
        let output = "Daniel              en_GB    # Hello!\nBad News            en_US    # Hi\nEddy (German) de_DE # one space\n\n";
        let voices = of_this_mac(output);
        let ids: Vec<_> = voices.iter().map(|voice| voice.id.as_str()).collect();
        assert_eq!(ids, ["Daniel", "Bad News"]);
        assert_eq!(voices[0].lang, "en");
        let spoken = list(&voices, "local-device", Some("en"));
        assert_eq!(spoken[1]["model"], "local-device/Bad News");
        assert_eq!(list(&voices, "local-device", Some("vi")), json!([]));
    }
}
