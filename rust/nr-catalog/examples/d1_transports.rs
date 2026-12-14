//! D1 probe for provider thinking formats and safe transport metadata.
//!
//! Usage: cargo run --quiet --example d1_transports

use nr_catalog::Catalog;
use serde_json::json;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let catalog = Catalog::load()?;
    let providers = catalog
        .providers()
        .iter()
        .map(|provider| {
            let transports = provider
                .transports
                .iter()
                .map(|transport| {
                    json!({
                        "format": transport.format,
                        "thinkingFormat": transport.format.as_deref().and_then(|format| {
                            catalog.transport_thinking_format(&provider.id, format)
                        }),
                    })
                })
                .collect::<Vec<_>>();
            json!({
                "id": provider.id,
                "aliases": provider.aliases,
                "thinkingFormat": catalog.provider_thinking_format(&provider.id),
                "transports": transports,
            })
        })
        .collect::<Vec<_>>();
    println!("{}", serde_json::to_string(&providers)?);
    Ok(())
}
