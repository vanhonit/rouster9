//! Port of open-sse/config/ttsModels.js and googleTtsLanguages.js: the whole table, in source order.
use serde_json::{Map, Value};

type Pair = (&'static str, &'static str);

// ttsModels.js:4-18 (VOICES), in the order `v(...)` picks them.
// ttsModels.js:23 VOICES_STANDARD
const VOICES_STANDARD: &[Pair] = &[
    ("alloy", "Alloy"),
    ("ash", "Ash"),
    ("coral", "Coral"),
    ("echo", "Echo"),
    ("fable", "Fable"),
    ("nova", "Nova"),
    ("onyx", "Onyx"),
    ("sage", "Sage"),
    ("shimmer", "Shimmer"),
];
// ttsModels.js:25 VOICES_FULL
const VOICES_FULL: &[Pair] = &[
    ("alloy", "Alloy"),
    ("ash", "Ash"),
    ("ballad", "Ballad"),
    ("cedar", "Cedar"),
    ("coral", "Coral"),
    ("echo", "Echo"),
    ("fable", "Fable"),
    ("marin", "Marin"),
    ("nova", "Nova"),
    ("onyx", "Onyx"),
    ("sage", "Sage"),
    ("shimmer", "Shimmer"),
    ("verse", "Verse"),
];
// ttsModels.js:28-34 GEMINI_VOICES (id doubles as name)
const GEMINI_VOICES: &[&str] = &[
    "Zephyr",
    "Puck",
    "Charon",
    "Kore",
    "Fenrir",
    "Leda",
    "Orus",
    "Aoede",
    "Callirrhoe",
    "Autonoe",
    "Enceladus",
    "Iapetus",
    "Umbriel",
    "Algieba",
    "Despina",
    "Erinome",
    "Algenib",
    "Rasalgethi",
    "Laomedeia",
    "Achernar",
    "Alnilam",
    "Schedar",
    "Gacrux",
    "Pulcherrima",
    "Achird",
    "Zubenelgenubi",
    "Vindemiatrix",
    "Sadachbia",
    "Sadaltager",
    "Sulafat",
];
// ttsModels.js:39-49 MIMO_VOICES (keys: type first)
const MIMO_VOICES: &[Pair] = &[
    ("mimo_default", "mimo_default"),
    ("冰糖", "冰糖"),
    ("茉莉", "茉莉"),
    ("苏打", "苏打"),
    ("白桦", "白桦"),
    ("Mia", "Mia"),
    ("Chloe", "Chloe"),
    ("Milo", "Milo"),
    ("Dean", "Dean"),
];
// ttsModels.js:104-108 OPENROUTER_ELEVENLABS_VOICES
const OPENROUTER_ELEVENLABS_VOICES: &[Pair] = &[
    ("george", "George"),
    ("sarah", "Sarah"),
    ("adam", "Adam"),
    ("alice", "Alice"),
    ("bella", "Bella"),
    ("bill", "Bill"),
    ("brian", "Brian"),
    ("callum", "Callum"),
    ("charlie", "Charlie"),
    ("chris", "Chris"),
    ("daniel", "Daniel"),
    ("eric", "Eric"),
    ("harry", "Harry"),
    ("jessica", "Jessica"),
    ("laura", "Laura"),
    ("liam", "Liam"),
    ("lily", "Lily"),
    ("matilda", "Matilda"),
    ("river", "River"),
    ("roger", "Roger"),
    ("will", "Will"),
];
// ttsModels.js:52-96 PHONON_VOICES_FULL
const PHONON_VOICES_FULL: &[Pair] = &[
    ("default", "Default (Neutral)"),
    ("Zoey", "Zoey (US Female)"),
    ("Juniper", "Juniper (US Female)"),
    ("Everly", "Everly (US Female)"),
    ("Harper", "Harper (US Female)"),
    ("Hadley", "Hadley (US Female)"),
    ("Delia", "Delia (US Female)"),
    ("Easton", "Easton (US Male)"),
    ("Micah", "Micah (US Male)"),
    ("Trevor", "Trevor (US Male)"),
    ("Russell", "Russell (US Male)"),
    ("Preston", "Preston (US Male)"),
    ("Miles", "Miles (US Male)"),
    ("Maeve", "Maeve (UK Female)"),
    ("Freya", "Freya (UK Female)"),
    ("Pippa", "Pippa (UK Female)"),
    ("Elodie-Rose", "Elodie-Rose (UK Female)"),
    ("Imogen", "Imogen (UK Female)"),
    ("Lottie", "Lottie (UK Female)"),
    ("Bryony", "Bryony (UK Female)"),
    ("Alfie", "Alfie (UK Male)"),
    ("Hugh", "Hugh (UK Male)"),
    ("Edwin", "Edwin (UK Male)"),
    ("Spencer", "Spencer (UK Male)"),
    ("Toby", "Toby (UK Male)"),
    ("Teddy", "Teddy (UK Male)"),
    ("Azgorath", "Azgorath (Character)"),
    ("Captain Silas Blackwater", "Captain Silas (Character)"),
    ("Fairy Godmother", "Fairy Godmother (Character)"),
    ("Fennick the Young Elf", "Fennick Elf (Character)"),
    ("Grub the Ogre", "Grub the Ogre (Character)"),
    ("Master Aldric", "Master Aldric (Character)"),
    ("Morwenna of the Deep", "Morwenna (Character)"),
    ("Old Mortlake", "Old Mortlake (Character)"),
    ("Sir Bramwell", "Sir Bramwell (Character)"),
    ("The Snow Queen", "Snow Queen (Character)"),
    (
        "The Thing Under the Stairs",
        "Thing Under Stairs (Character)",
    ),
    ("Vyrmathrax the Ancient", "Vyrmathrax (Character)"),
];
// ttsModels.js:98-100 PHONON_DEFAULT_VOICE
const PHONON_DEFAULT_VOICE: &[Pair] = &[("default", "Default")];

// googleTtsLanguages.js:1-62
const GOOGLE_TTS_LANGUAGES: &[Pair] = &[
    ("af", "Afrikaans"),
    ("ar", "Arabic"),
    ("bg", "Bulgarian"),
    ("bn", "Bengali"),
    ("bs", "Bosnian"),
    ("ca", "Catalan"),
    ("cs", "Czech"),
    ("cy", "Welsh"),
    ("da", "Danish"),
    ("de", "German"),
    ("el", "Greek"),
    ("en", "English"),
    ("eo", "Esperanto"),
    ("es", "Spanish"),
    ("et", "Estonian"),
    ("fi", "Finnish"),
    ("fr", "French"),
    ("gu", "Gujarati"),
    ("hi", "Hindi"),
    ("hr", "Croatian"),
    ("hu", "Hungarian"),
    ("hy", "Armenian"),
    ("id", "Indonesian"),
    ("is", "Icelandic"),
    ("it", "Italian"),
    ("ja", "Japanese"),
    ("jw", "Javanese"),
    ("km", "Khmer"),
    ("kn", "Kannada"),
    ("ko", "Korean"),
    ("la", "Latin"),
    ("lv", "Latvian"),
    ("mk", "Macedonian"),
    ("ml", "Malayalam"),
    ("mr", "Marathi"),
    ("my", "Myanmar (Burmese)"),
    ("ne", "Nepali"),
    ("nl", "Dutch"),
    ("no", "Norwegian"),
    ("pl", "Polish"),
    ("pt", "Portuguese"),
    ("ro", "Romanian"),
    ("ru", "Russian"),
    ("si", "Sinhala"),
    ("sk", "Slovak"),
    ("sq", "Albanian"),
    ("sr", "Serbian"),
    ("su", "Sundanese"),
    ("sv", "Swedish"),
    ("sw", "Swahili"),
    ("ta", "Tamil"),
    ("te", "Telugu"),
    ("th", "Thai"),
    ("tl", "Filipino"),
    ("tr", "Turkish"),
    ("uk", "Ukrainian"),
    ("ur", "Urdu"),
    ("vi", "Vietnamese"),
    ("zh-CN", "Chinese (Simplified)"),
    ("zh-TW", "Chinese (Traditional)"),
];

/// A voice list and the key order its entries are built with.
#[derive(Clone, Copy)]
enum List {
    /// `{ id, name, type }`
    Pairs(&'static [Pair]),
    /// `{ type, id, name }` (MIMO_VOICES spreads `v` after `type`)
    TypeFirst(&'static [Pair]),
    /// `{ id, name: id, type }`
    Ids(&'static [&'static str]),
}

struct Provider {
    name: &'static str,
    models: Option<&'static [Pair]>,
    voices: &'static [(&'static str, List)],
    all_voices: Option<List>,
    defaults: Option<&'static [Pair]>,
}

const P: fn(&'static [Pair]) -> List = List::Pairs;
const STD: List = List::Pairs(VOICES_STANDARD);
const FULL: List = List::Pairs(VOICES_FULL);
const GEMINI: List = List::Ids(GEMINI_VOICES);
const PH_FULL: List = List::Pairs(PHONON_VOICES_FULL);
const PH_DEF: List = List::Pairs(PHONON_DEFAULT_VOICE);

// ttsModels.js:103-225 TTS_MODELS_CONFIG, providers in source order.
const CONFIG: &[Provider] = &[
    Provider {
        name: "openai",
        models: Some(&[
            ("gpt-4o-mini-tts", "GPT-4o Mini TTS"),
            ("tts-1-hd", "TTS-1 HD"),
            ("tts-1", "TTS-1"),
        ]),
        voices: &[("gpt-4o-mini-tts", FULL), ("tts-1", STD), ("tts-1-hd", STD)],
        all_voices: Some(FULL),
        defaults: None,
    },
    Provider {
        name: "openrouter",
        models: Some(&[
            ("elevenlabs/eleven-v4-turbo", "Eleven v4 Turbo"),
            ("fish-audio/drama-3", "Fish Audio Drama 3"),
            ("openai/gpt-4o-mini-tts", "GPT-4o Mini TTS"),
            ("openai/tts-1-hd", "TTS-1 HD"),
            ("openai/tts-1", "TTS-1"),
        ]),
        voices: &[
            (
                "elevenlabs/eleven-v4-turbo",
                List::Pairs(OPENROUTER_ELEVENLABS_VOICES),
            ),
            // An empty array is truthy in JS: no voices, not the fallback list.
            ("fish-audio/drama-3", List::Pairs(&[])),
            ("openai/gpt-4o-mini-tts", FULL),
            ("openai/tts-1", STD),
            ("openai/tts-1-hd", STD),
        ],
        all_voices: Some(FULL),
        defaults: None,
    },
    Provider {
        name: "elevenlabs",
        models: Some(&[
            ("eleven_v4", "Eleven v4 (Best quality)"),
            ("eleven_v4_turbo", "Eleven v4 Turbo (Realtime)"),
            ("eleven_flash_v2_5", "Flash v2.5 (Fastest, cheap)"),
            ("eleven_flash_v2", "Flash v2 (English)"),
            ("eleven_multilingual_v2", "Multilingual v2 (Stable)"),
            ("eleven_v3", "Eleven v3 (Previous gen)"),
        ]),
        voices: &[],
        all_voices: None,
        defaults: None,
    },
    Provider {
        name: "edge-tts",
        models: None,
        voices: &[],
        all_voices: None,
        defaults: Some(&[
            ("en-US-AriaNeural", "Aria (en-US)"),
            ("en-US-GuyNeural", "Guy (en-US)"),
            ("en-GB-SoniaNeural", "Sonia (en-GB)"),
            ("vi-VN-HoaiMyNeural", "Hoai My (vi-VN)"),
            ("vi-VN-NamMinhNeural", "Nam Minh (vi-VN)"),
            ("zh-CN-XiaoxiaoNeural", "Xiaoxiao (zh-CN)"),
            ("zh-CN-YunxiNeural", "Yunxi (zh-CN)"),
            ("fr-FR-DeniseNeural", "Denise (fr-FR)"),
            ("de-DE-KatjaNeural", "Katja (de-DE)"),
            ("ja-JP-NanamiNeural", "Nanami (ja-JP)"),
            ("ko-KR-SunHiNeural", "SunHi (ko-KR)"),
        ]),
    },
    Provider {
        name: "local-device",
        models: None,
        voices: &[],
        all_voices: None,
        defaults: Some(&[("default", "System Default Voice")]),
    },
    Provider {
        name: "google-tts",
        models: None,
        voices: &[],
        all_voices: None,
        defaults: Some(GOOGLE_TTS_LANGUAGES),
    },
    Provider {
        name: "gemini",
        models: Some(&[
            ("gemini-3.1-flash-tts-preview", "Gemini 3.1 Flash TTS"),
            ("gemini-2.5-flash-preview-tts", "Gemini 2.5 Flash TTS"),
            ("gemini-2.5-pro-preview-tts", "Gemini 2.5 Pro TTS"),
        ]),
        voices: &[
            ("gemini-3.1-flash-tts-preview", GEMINI),
            ("gemini-2.5-flash-preview-tts", GEMINI),
            ("gemini-2.5-pro-preview-tts", GEMINI),
        ],
        all_voices: Some(GEMINI),
        defaults: None,
    },
    Provider {
        name: "xiaomi-mimo",
        models: Some(&[("mimo-v2.5-tts", "MiMo V2.5 TTS")]),
        voices: &[("mimo-v2.5-tts", List::TypeFirst(MIMO_VOICES))],
        all_voices: None,
        defaults: None,
    },
    Provider {
        name: "ollama-local",
        models: Some(&[
            ("phonon:latest", "Phonon (Latest)"),
            ("phonon", "Phonon"),
            ("phonon:multilingual", "Phonon Multilingual"),
            ("phonon:40m-multilingual", "Phonon 40M Multilingual"),
            ("phonon:en", "Phonon English"),
            ("phonon:31m-en", "Phonon 31M English"),
            ("phonon:40m-en", "Phonon 40M English"),
            ("phonon:de", "Phonon German"),
            ("phonon:40m-de", "Phonon 40M German"),
            ("phonon:es", "Phonon Spanish"),
            ("phonon:40m-es", "Phonon 40M Spanish"),
            ("phonon:fr", "Phonon French"),
            ("phonon:40m-fr", "Phonon 40M French"),
            ("phonon:pt", "Phonon Portuguese"),
            ("phonon:40m-pt", "Phonon 40M Portuguese"),
        ]),
        voices: &[
            ("phonon:latest", PH_FULL),
            ("phonon", PH_FULL),
            ("phonon:en", PH_FULL),
            ("phonon:31m-en", PH_FULL),
            ("phonon:40m-en", PH_FULL),
            ("phonon:multilingual", PH_DEF),
            ("phonon:40m-multilingual", PH_DEF),
            ("phonon:de", PH_DEF),
            ("phonon:40m-de", PH_DEF),
            ("phonon:es", PH_DEF),
            ("phonon:40m-es", PH_DEF),
            ("phonon:fr", PH_DEF),
            ("phonon:40m-fr", PH_DEF),
            ("phonon:pt", PH_DEF),
            ("phonon:40m-pt", PH_DEF),
        ],
        all_voices: Some(PH_FULL),
        defaults: None,
    },
];

fn entry(keys: [(&str, &str); 3]) -> Value {
    let mut m = Map::new();
    for (k, v) in keys {
        m.insert(k.to_string(), Value::String(v.to_string()));
    }
    Value::Object(m)
}

fn list(l: List) -> Value {
    let items = match l {
        List::Pairs(p) => p
            .iter()
            .map(|(id, name)| entry([("id", id), ("name", name), ("type", "tts")]))
            .collect(),
        List::TypeFirst(p) => p
            .iter()
            .map(|(id, name)| entry([("type", "tts"), ("id", id), ("name", name)]))
            .collect(),
        List::Ids(ids) => ids
            .iter()
            .map(|id| entry([("id", id), ("name", id), ("type", "tts")]))
            .collect(),
    };
    Value::Array(items)
}

/// JS `ToPropertyKey` for the values a JSON-shaped argument can hold.
fn property_key(v: &Value) -> String {
    if crate::js::is_undefined(v) {
        return "undefined".into();
    }
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => crate::js::number_to_string(n.as_f64().unwrap_or(f64::NAN)),
        Value::String(s) => s.clone(),
        // Array.prototype.join: null and undefined elements become "".
        Value::Array(a) => a
            .iter()
            .map(|x| {
                if x.is_null() || crate::js::is_undefined(x) {
                    String::new()
                } else {
                    property_key(x)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
    }
}

/// `getTtsVoicesForModel(provider, modelId)` (ttsModels.js:228-232).
pub fn voices_for_model(provider: &Value, model: &Value) -> Value {
    let p = property_key(provider);
    let Some(cfg) = CONFIG.iter().find(|c| c.name == p) else {
        return Value::Null;
    };
    // `if (!cfg?.voices) return null;`
    if cfg.voices.is_empty() {
        return Value::Null;
    }
    let m = property_key(model);
    match cfg.voices.iter().find(|(id, _)| *id == m) {
        Some((_, l)) => list(*l),
        None => cfg.all_voices.map(list).unwrap_or(Value::Null),
    }
}

/// `buildTtsProviderModels()` (ttsModels.js:235-246).
pub fn provider_models() -> Value {
    let mut out = Map::new();
    for cfg in CONFIG {
        if let Some(models) = cfg.models {
            out.insert(format!("{}-tts-models", cfg.name), list(P(models)));
        }
        if let Some(all) = cfg.all_voices {
            out.insert(format!("{}-tts-voices", cfg.name), list(all));
        }
        if let Some(defaults) = cfg.defaults {
            out.insert(cfg.name.to_string(), list(P(defaults)));
        }
    }
    // Reassigning existing keys keeps their position (both already set above).
    out.insert("openai-tts-voices".into(), list(FULL));
    out.insert("openrouter-tts-voices".into(), list(FULL));
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_models_get_nine_voices() {
        let v = voices_for_model(&Value::from("openai"), &Value::from("tts-1"));
        assert_eq!(v.as_array().map(Vec::len), Some(9));
    }

    #[test]
    fn unknown_model_falls_back_to_all_voices_or_null() {
        let gem = voices_for_model(&Value::from("gemini"), &Value::from("nope"));
        assert_eq!(gem.as_array().map(Vec::len), Some(30));
        let mimo = voices_for_model(&Value::from("xiaomi-mimo"), &Value::from("nope"));
        assert!(mimo.is_null());
        let eleven = voices_for_model(&Value::from("elevenlabs"), &Value::from("eleven_v4"));
        assert!(eleven.is_null());
    }

    #[test]
    fn array_key_coerces_like_js() {
        let v = voices_for_model(&serde_json::json!(["openai"]), &Value::from("tts-1"));
        assert_eq!(v.as_array().map(Vec::len), Some(9));
    }

    #[test]
    fn provider_models_keys_in_source_order() {
        let v = provider_models();
        let keys: Vec<&str> = v
            .as_object()
            .map(|o| o.keys().map(String::as_str).collect())
            .unwrap_or_default();
        assert_eq!(
            keys,
            [
                "openai-tts-models",
                "openai-tts-voices",
                "openrouter-tts-models",
                "openrouter-tts-voices",
                "elevenlabs-tts-models",
                "edge-tts",
                "local-device",
                "google-tts",
                "gemini-tts-models",
                "gemini-tts-voices",
                "xiaomi-mimo-tts-models",
                "ollama-local-tts-models",
                "ollama-local-tts-voices",
            ]
        );
        assert_eq!(v["google-tts"].as_array().map(Vec::len), Some(60));
    }
}
