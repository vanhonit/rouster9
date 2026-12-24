//! The Rust side of rust/testkit/catalog-sync-diff.mjs: what a sync writes, then every lookup with
//! that file and the declared capabilities installed, through both ports of
//! `getCapabilitiesForModel`. Files only: no database and no network.
//!
//! Usage: catalog_sync_probe <spec.json> <out.json>
use std::sync::Arc;

use nr_xlate_shared::catalog::overlay::{self, Declared, Overlay};
use nr_xlate_shared::catalog::{Catalog, sync};
use nr_xlate_shared::providers_capabilities::get_capabilities_for_model;
use serde_json::{Value, json};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(spec), Some(out)) = (args.next(), args.next()) else {
        return Err("usage: catalog_sync_probe <spec.json> <out.json>".into());
    };
    let spec: Value = serde_json::from_str(&std::fs::read_to_string(spec)?)?;
    let tables = Catalog::load()?;
    let upstream = std::fs::read_to_string(spec["upstream"].as_str().ok_or("no upstream")?)?;
    let upstream: Value = serde_json::from_str(&upstream)?;
    let upstream = upstream.as_object().ok_or("upstream is not an object")?;
    let built = sync::build(upstream, &tables);
    let slim = sync::slim(upstream);

    let declared = Arc::new(Declared::from_rows(&spec["customModels"], &spec["nodes"]));
    let file = spec["file"].as_str().ok_or("no file")?;
    let declared = Box::new(move || Arc::clone(&declared));
    overlay::install(Some(Arc::new(Overlay::new(file.into(), declared))));
    let (mut catalog, mut port) = (Vec::new(), Vec::new());
    for case in spec["cases"].as_array().into_iter().flatten() {
        let (provider, model, source) = (&case[0], &case[1], &case[2]);
        catalog.push(Value::Object(tables.get_capabilities_for_model(
            provider.as_str(),
            model.as_str(),
            source.as_str(),
        )));
        port.push(get_capabilities_for_model(
            provider.clone(),
            model.clone(),
            Some(source.clone()).filter(|source| !source.is_null()),
        )?);
    }
    let answer = json!({"built": built, "slim": slim, "catalog": catalog, "port": port});
    std::fs::write(out, answer.to_string())?;
    Ok(())
}
