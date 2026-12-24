//! Turns long context into images with the PXPipe package: `open-sse/rtk/pxpipe.js`. The package
//! is JavaScript, so the caller brings the program that runs it.
use nr_jsw::{self as js, truthy};
use nr_xlate_consts::formats;
use serde_json::{Value, json};

use crate::util::{given, length, number_or_zero, set, text, to_fixed};

const DEFAULT_TIMEOUT_MS: f64 = 15_000.0;
const DEFAULT_MIN_CHARS: f64 = 25_000.0;
const CHARS_PER_TOKEN: f64 = 4.0;
/// Anthropic bills an image by its pixels.
const PIXELS_PER_TOKEN: f64 = 750.0;
const TOKENS_PER_IMAGE: f64 = 4761.0;

/// Runs the package on the JSON text of a request.
pub trait PxpipeTransform {
    /// `{applied, reason, detail, info, cache, body}` with the new body as JSON text, or `None`
    /// when the time is over.
    fn transform(
        &mut self,
        body: &str,
        model: &Value,
        min_chars: f64,
        timeout_ms: f64,
    ) -> Result<Option<Value>, String>;
}

/// `Number(value) > 0 ? Number(value) : other`
fn positive_or(value: &Value, other: f64) -> f64 {
    let number = js::to_number(value);
    if number > 0.0 { number } else { other }
}

/// `Math.round`
fn round(number: f64) -> f64 {
    (number + 0.5).floor()
}

fn skipped(reason: &str) -> Value {
    json!({"applied": false, "reason": reason})
}

/// Answers the new body, if there is one, and what happened.
pub fn compress_with_pxpipe(
    body: &Value,
    format: &str,
    model: &Value,
    min_chars: &Value,
    timeout_ms: &Value,
    transform: Option<&mut dyn PxpipeTransform>,
    now_ms: &mut dyn FnMut() -> f64,
) -> (Option<Value>, Value) {
    let Some(transform) = transform else {
        return (None, skipped("not_installed"));
    };
    if !truthy(body) {
        return (None, skipped("missing_body"));
    }
    if format != formats::CLAUDE {
        let mut summary = skipped("unsupported_format");
        set(&mut summary, "detail", json!(format));
        return (None, summary);
    }
    let start = now_ms();
    let source = js::stringify(body);
    let chars = length(&source) as f64;
    let threshold = positive_or(min_chars, DEFAULT_MIN_CHARS);
    if chars < threshold {
        let mut summary = skipped("below_threshold");
        set(&mut summary, "originalChars", js::number(chars));
        set(&mut summary, "threshold", js::number(threshold));
        return (None, summary);
    }
    let limit = positive_or(timeout_ms, DEFAULT_TIMEOUT_MS);
    let result = transform.transform(&source, model, threshold, limit);
    let mut left = |reason: &str, detail: Option<Value>| {
        let mut summary = skipped(reason);
        if let Some(detail) = detail {
            set(&mut summary, "detail", detail);
        }
        set(&mut summary, "originalChars", js::number(chars));
        set(&mut summary, "durationMs", js::number(now_ms() - start));
        (None, summary)
    };
    let result = match result {
        Ok(Some(result)) => result,
        Ok(None) => return left("timeout", None),
        Err(error) => return left("transform_error", Some(json!(error))),
    };
    if given(&result, "applied").is_none() {
        let reason = text(&result, "reason").filter(|reason| !reason.is_empty());
        return left(
            reason.unwrap_or("passthrough"),
            result.get("detail").cloned(),
        );
    }
    let new = serde_json::from_str::<Value>(text(&result, "body").unwrap_or_default());
    let new = match new {
        Ok(new) => new,
        Err(error) => return left("transform_error", Some(json!(error.to_string()))),
    };
    let summary = applied(chars, &new, &result, now_ms() - start);
    (Some(new), summary)
}

fn applied(chars: f64, new: &Value, result: &Value, duration: f64) -> Value {
    let info = result.get("info").unwrap_or(&Value::Null);
    let [imaged, images, pixels, bytes] =
        ["compressedChars", "imageCount", "imagePixels", "imageBytes"]
            .map(|key| number_or_zero(info, key));
    let or = |number: f64, other: f64| if number == 0.0 { other } else { number };
    // The new body has more bytes, but its images are billed by size and not by length.
    let by_size = if pixels == 0.0 {
        images * TOKENS_PER_IMAGE
    } else {
        round(pixels / PIXELS_PER_TOKEN)
    };
    let image_tokens = or(number_or_zero(info, "imageTokens"), by_size);
    let before = or(
        number_or_zero(info, "baselineTokens"),
        round(chars / CHARS_PER_TOKEN),
    );
    let after = round((chars - imaged).max(0.0) / CHARS_PER_TOKEN) + image_tokens;
    let saved = (before - after).max(0.0);
    let share = if before > 0.0 {
        to_fixed(saved / before * 100.0, 2).parse().unwrap_or(0.0)
    } else {
        0.0
    };
    let owns = result.pointer("/cache/ownsCacheControl") == Some(&Value::Bool(true));
    json!({
        "applied": true, "reason": "applied", "originalChars": js::number(chars),
        "compressedBodyChars": length(&js::stringify(new)), "imagedChars": js::number(imaged),
        "imageCount": js::number(images), "imageBytes": js::number(bytes),
        "tokensBeforeEst": js::number(before), "tokensAfterEst": js::number(after),
        "durationMs": js::number(duration), "cacheOwnsControl": owns,
        "tokensSavedEst": js::number(saved), "savedPct": js::number(share),
    })
}

pub fn format_pxpipe_log(summary: &Value) -> Option<String> {
    given(summary, "applied")?;
    let show = |key: &str| js::to_string(&nr_jsw::props::opt(summary, key));
    Some(format!(
        "imaged {}ch → {} image(s) | est {}→{} tokens (-{}%) | {}ms",
        show("imagedChars"),
        show("imageCount"),
        show("tokensBeforeEst"),
        show("tokensAfterEst"),
        show("savedPct"),
        show("durationMs")
    ))
}
