//! `handleFusionChat` (open-sse/services/combo.js:665-905) without the sending: every member
//! answers in parallel, then a judge writes one answer from theirs. The caller sends and waits.
//! Proof: rust/testkit/fusion-diff.mjs.
use nr_jsw::{js_to_string, truthy};
use nr_xlate_shared::formats_gemini::extract_text_content;
use serde_json::{Value, json};

/// `FUSION_DEFAULTS`.
const MIN_PANEL: f64 = 2.0;
const GRACE_MS: f64 = 8000.0;
const HARD_TIMEOUT_MS: f64 = 90_000.0;
/// `setTimeout` takes 1 ms for a delay outside `1..=2^31-1`.
const MAX_TIMER_MS: f64 = 2_147_483_647.0;

#[derive(Debug, Clone, PartialEq)]
pub enum Next {
    /// Send the client's own request to this model; its answer is the combo's.
    Direct(String),
    /// Send this request to the judge; its answer is the combo's.
    Judge { model: String, body: Value },
    /// An answer made here: `{status, headers, body}`.
    Answer(Value),
}

/// One fusion request with a panel of at least two.
#[derive(Debug, Clone, PartialEq)]
pub struct Fusion {
    pub panel: Vec<String>,
    pub judge: String,
    pub quorum: f64,
    pub grace_ms: u64,
    pub hard_timeout_ms: u64,
}

fn failure(status: i64, message: &str) -> Next {
    Next::Answer(json!({
        "status": status,
        "headers": [["content-type", "application/json"]],
        "body": {"error": {"message": message}},
    }))
}

fn timer_ms(value: f64) -> u64 {
    if (1.0..=MAX_TIMER_MS).contains(&value) {
        value as u64
    } else {
        1
    }
}

/// The judge the settings name; `None` is the first member.
pub fn chosen_judge(own: &Value) -> Option<String> {
    let name = nr_jsw::js_trim(own.as_str()?);
    (!name.is_empty()).then_some(name)
}

impl Fusion {
    /// `own` is `settings.comboStrategies[name]`. `Err` when there is nothing to fuse.
    pub fn new(models: &[String], own: &Value) -> Result<Self, Next> {
        let panel: Vec<String> = models.iter().filter(|m| !m.is_empty()).cloned().collect();
        let first = match panel.as_slice() {
            [] => return Err(failure(400, "Fusion combo has no models")),
            [only] => return Err(Next::Direct(only.clone())),
            [first, ..] => first.clone(),
        };
        let tuning = &own["fusionTuning"];
        let number = |name: &str, default: f64| tuning.get(name).map_or(default, nr_jsw::to_number);
        let wanted = number("minPanel", MIN_PANEL);
        // `Math.min(Math.max(2, NaN), n)` is NaN: the quorum is never reached.
        let quorum = if wanted.is_nan() {
            wanted
        } else {
            wanted.max(MIN_PANEL).min(panel.len() as f64)
        };
        Ok(Self {
            judge: chosen_judge(&own["judgeModel"]).unwrap_or(first),
            quorum,
            grace_ms: timer_ms(number("stragglerGraceMs", GRACE_MS)),
            hard_timeout_ms: timer_ms(number("panelHardTimeoutMs", HARD_TIMEOUT_MS)),
            panel,
        })
    }

    /// combo.js:872-905: `answers` are the texts that arrived, in the order of the panel.
    pub fn conclude(&self, body: &Value, answers: &[(String, String)]) -> Next {
        match answers {
            [] => failure(503, "All fusion panel models failed"),
            [(model, _)] => Next::Direct(model.clone()),
            _ => Next::Judge {
                model: self.judge.clone(),
                body: append_user_turn(body, &judge_prompt(answers)),
            },
        }
    }
}

/// `collectPanel`: when to stop waiting for the rest of the panel.
#[derive(Debug)]
pub struct Quorum {
    left: usize,
    ok: f64,
    needed: f64,
    in_grace: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settled {
    Wait,
    /// Enough answers: the others get the grace period from now on.
    StartGrace,
    All,
}

impl Quorum {
    pub fn new(fusion: &Fusion) -> Self {
        Self {
            left: fusion.panel.len(),
            ok: 0.0,
            needed: fusion.quorum,
            in_grace: false,
        }
    }

    /// One member answered or failed; `ok` is a 2xx status.
    pub fn settle(&mut self, ok: bool) -> Settled {
        self.left = self.left.saturating_sub(1);
        self.ok += f64::from(u8::from(ok));
        if self.left == 0 {
            Settled::All
        } else if self.ok >= self.needed && !self.in_grace {
            self.in_grace = true;
            Settled::StartGrace
        } else {
            Settled::Wait
        }
    }
}

/// What the panel gets: no tools, no stream, earlier tool turns as prose.
pub fn panel_body(body: &Value) -> Result<Value, String> {
    let mut out = without_tools(body);
    nr_jsw::delete(&mut out, "stream_options");
    out["stream"] = json!(false);
    for name in ["messages", "input"] {
        if let Some(turns) = body[name].as_array() {
            out[name] = flatten_tool_history(turns)?;
            break;
        }
    }
    Ok(out)
}

/// `const { tools, tool_choice, ...cleanBody } = body` (chat.js:153).
pub fn without_tools(body: &Value) -> Value {
    let mut out = if body.is_object() {
        body.clone()
    } else {
        json!({})
    };
    for name in ["tools", "tool_choice"] {
        nr_jsw::delete(&mut out, name);
    }
    out
}

fn text_of(content: &Value) -> Result<String, String> {
    let text = extract_text_content(content.clone(), None)?;
    Ok(text.as_str().unwrap_or_default().to_owned())
}

/// `extractTextContent(content) || String(content ?? "")`.
fn text_or_string(content: &Value) -> Result<String, String> {
    let text = text_of(content)?;
    if !text.is_empty() || content.is_null() {
        return Ok(text);
    }
    Ok(js_to_string(content))
}

/// `value || "tool"`, as `Array.join` prints it.
fn name_of(values: &[&Value]) -> String {
    let found = values.iter().find(|value| truthy(value));
    found.map_or_else(|| "tool".to_owned(), |value| js_to_string(value))
}

fn add_line(text: &mut String, line: &str) {
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(line);
}

fn called(names: &[String]) -> String {
    format!("[Called tools: {}]", names.join(", "))
}

fn result(text: &str) -> String {
    format!("[Tool result: {text}]")
}

/// `flattenToolHistory`: the panel keeps the context but cannot go on calling tools.
fn flatten_tool_history(turns: &[Value]) -> Result<Value, String> {
    let turns = turns.iter().filter(|turn| truthy(turn));
    turns
        .map(flatten_turn)
        .collect::<Result<Vec<_>, _>>()
        .map(Value::Array)
}

fn flatten_turn(turn: &Value) -> Result<Value, String> {
    let role = turn["role"].as_str().unwrap_or_default();
    if matches!(role, "tool" | "function") {
        let text = result(&text_or_string(&turn["content"])?);
        return Ok(json!({"role": "assistant", "content": text}));
    }
    let mut out = turn.clone();
    if let Some(calls) = turn["tool_calls"]
        .as_array()
        .filter(|_| role == "assistant")
    {
        let names = calls
            .iter()
            .map(|call| name_of(&[&call["function"]["name"], &call["name"]]));
        let mut text = text_of(&turn["content"])?;
        add_line(&mut text, &called(&names.collect::<Vec<_>>()));
        nr_jsw::delete(&mut out, "tool_calls");
        out["content"] = json!(text);
        return Ok(out);
    }
    let Some(blocks) = turn["content"].as_array() else {
        return Ok(out);
    };
    let (mut texts, mut names, mut results) = (Vec::new(), Vec::new(), Vec::new());
    for block in blocks {
        match block["type"].as_str() {
            Some("text") if truthy(&block["text"]) => texts.push(js_to_string(&block["text"])),
            Some("tool_use") => names.push(name_of(&[&block["name"]])),
            Some("tool_result") => results.push(text_or_string(&block["content"])?),
            _ => {}
        }
    }
    if names.is_empty() && results.is_empty() {
        return Ok(out);
    }
    let mut text = texts.join("\n");
    if !names.is_empty() {
        add_line(&mut text, &called(&names));
    }
    if !results.is_empty() {
        add_line(&mut text, &result(&results.join("\n")));
    }
    out["content"] = json!(text);
    Ok(out)
}

/// `p?.text || ""` of each part, joined.
fn part_texts(parts: &Value) -> String {
    let parts = parts.as_array().into_iter().flatten();
    let texts = parts.map(|part| &part["text"]).filter(|text| truthy(text));
    texts.map(js_to_string).collect()
}

/// `extractPanelText`: the text of a finished answer in any client format, "" when it has none.
pub fn panel_text(answer: &Value) -> Result<String, String> {
    let filled = |text: &String| !nr_jsw::js_trim(text).is_empty();
    let choice = &answer["choices"][0];
    let message = [&choice["message"], &choice["delta"]];
    let message = message.into_iter().find(|message| !message.is_null());
    let output = answer["output"].as_array().into_iter().flatten();
    let candidates = [
        text_of(message.map_or(&Value::Null, |message| &message["content"]))?,
        choice["text"].as_str().unwrap_or_default().to_owned(),
        text_of(&answer["content"])?,
        part_texts(&answer["candidates"][0]["content"]["parts"]),
        output.map(|item| part_texts(&item["content"])).collect(),
    ];
    Ok(candidates.into_iter().find(filled).unwrap_or_default())
}

/// `appendUserTurn`.
fn append_user_turn(body: &Value, text: &str) -> Value {
    let mut out = body.clone();
    let turn = json!({"role": "user", "content": text});
    // Looked up in `body`: indexing `out` to change it would add the missing names.
    let names = ["messages", "input", "contents"];
    let name = names.into_iter().find(|name| body[*name].is_array());
    let turn = if name == Some("contents") {
        json!({"role": "user", "parts": [{"text": text}]})
    } else {
        turn
    };
    match name.and_then(|name| out[name].as_array_mut()) {
        Some(turns) => turns.push(turn),
        None => out["messages"] = json!([turn]),
    }
    out
}

/// `buildJudgePrompt`, word for word.
fn judge_prompt(answers: &[(String, String)]) -> String {
    let sources = answers.iter().enumerate();
    let sources = sources.map(|(index, (_, text))| format!("[Source {}]\n{text}", index + 1));
    let panel = sources.collect::<Vec<_>>().join("\n\n");
    let count = answers.len();
    format!(
        "You are the JUDGE in a model-fusion panel. {count} expert models independently answered \
         the user's most recent request. Their responses are below, anonymized by source.\n\n\
         Do NOT mention that multiple models were used, and do NOT refer to the sources. Produce \
         ONE authoritative final answer addressed directly to the user.\n\n\
         First, internally analyze the panel along these dimensions: consensus (points most \
         sources agree on — treat as higher-confidence), contradictions (where they disagree — \
         resolve with your own judgment), partial coverage, unique insights only one source \
         surfaced, and blind spots every source missed. Then write the best possible final answer \
         grounded in that analysis — more complete and correct than any single response, with no \
         filler.\n\n\
         === PANEL RESPONSES ===\n{panel}\n=== END PANEL RESPONSES ===\n\n\
         Now write the final answer to the user's original request."
    )
}
