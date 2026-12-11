//! D1 probe: runs the ported static capability resolver over the harness-written spec
//! (`rust/testkit/d1-capabilities-diff.mjs`) and emits one JSON text per case, for a byte
//! compare with the original. Pure table lookups: no database, no network, no environment.
//!
//! Usage: d1_capabilities <spec.json> <out-file>

use nr_catalog::Catalog;
use nr_catalog::capabilities::{
    ResolveCaps, is_gemini_4_model, looks_like_vision_model, match_pattern,
};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

type AnyResult<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn text(value: &impl serde::Serialize) -> AnyResult<String> {
    Ok(serde_json::to_string(value)?)
}

/// `null` in the spec is the absent argument (`undefined` / `null` in the original).
fn opt_str(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}

fn resolve_all(catalog: &Catalog, cases: &[Value]) -> AnyResult<Vec<String>> {
    let mut out = Vec::with_capacity(cases.len());
    for case in cases {
        let resolved = catalog.get_capabilities_for_model(
            opt_str(case.get("p")),
            opt_str(case.get("m")),
            opt_str(case.get("cp")),
        );
        out.push(text(&resolved)?);
    }
    Ok(out)
}

fn aggregate_all(catalog: &Catalog, cases: &[Value]) -> AnyResult<Vec<String>> {
    let mut out = Vec::with_capacity(cases.len());
    for case in cases {
        let models: Vec<String> = case
            .get("models")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .map(|item| item.as_str().unwrap_or_default().to_owned())
                    .collect()
            })
            .unwrap_or_default();
        let lookup = case.get("lookup").and_then(Value::as_object);
        let override_caps = case.get("override").and_then(Value::as_object);
        let depth = case.get("depth").and_then(Value::as_u64).unwrap_or(0) as usize;
        let resolve_caps: ResolveCaps<'_> = &|full_id: &str| {
            override_caps
                .and_then(|overrides| overrides.get(full_id))
                .and_then(Value::as_object)
                .cloned()
        };
        let aggregated = catalog.aggregate_combo_capabilities(
            &models,
            lookup,
            override_caps.is_some().then_some(resolve_caps),
            depth,
        );
        out.push(text(&aggregated)?);
    }
    Ok(out)
}

fn main() -> AnyResult<()> {
    let mut args = std::env::args().skip(1);
    let spec_path = args
        .next()
        .ok_or("usage: d1_capabilities <spec.json> <out-file>")?;
    let out_path = args
        .next()
        .ok_or("usage: d1_capabilities <spec.json> <out-file>")?;
    if args.next().is_some() {
        return Err("usage: d1_capabilities <spec.json> <out-file>".into());
    }
    let spec: Value = serde_json::from_str(&std::fs::read_to_string(&spec_path)?)?;
    let cases = |key: &str| -> Vec<Value> {
        spec.get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };

    let catalog = Catalog::load()?;
    let mut out = Map::new();
    out.insert(
        "resolve".to_owned(),
        Value::Array(
            resolve_all(&catalog, &cases("resolve"))?
                .into_iter()
                .map(Value::String)
                .collect(),
        ),
    );
    out.insert(
        "match".to_owned(),
        Value::Array(
            cases("match")
                .iter()
                .map(|case| {
                    Value::Bool(match_pattern(
                        opt_str(case.get("pattern")).unwrap_or(""),
                        opt_str(case.get("model")).unwrap_or(""),
                    ))
                })
                .collect(),
        ),
    );
    out.insert(
        "vision".to_owned(),
        Value::Array(
            cases("vision")
                .iter()
                .map(|model| Value::Bool(looks_like_vision_model(model.as_str())))
                .collect(),
        ),
    );
    out.insert(
        "gemini4".to_owned(),
        Value::Array(
            cases("gemini4")
                .iter()
                .map(|model| Value::Bool(is_gemini_4_model(model.as_str())))
                .collect(),
        ),
    );
    out.insert(
        "thinking".to_owned(),
        Value::Array(
            cases("thinking")
                .iter()
                .map(|case| {
                    text(
                        &catalog
                            .thinking_levels_for(opt_str(case.get("p")), opt_str(case.get("m"))),
                    )
                })
                .collect::<AnyResult<Vec<_>>>()?
                .into_iter()
                .map(Value::String)
                .collect(),
        ),
    );
    out.insert(
        "aggregate".to_owned(),
        Value::Array(
            aggregate_all(&catalog, &cases("aggregate"))?
                .into_iter()
                .map(Value::String)
                .collect(),
        ),
    );
    // Key order of the output object is irrelevant to the harness; sort it for readability.
    let ordered: BTreeMap<String, Value> = out.into_iter().collect();
    std::fs::write(out_path, text(&ordered)?)?;
    Ok(())
}
