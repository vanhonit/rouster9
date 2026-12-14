//! The module data of `open-sse/shared/commandCodeHeaders.js` that the source reads from the
//! provider registry: `PROVIDERS.commandcode` (its `headers` are spread into every request).
//! Dumped from the original module by the lead and written as ONE string literal that the port
//! parses once (a table, as the pricing crate carries its own).

#![allow(dead_code)]

/// `PROVIDERS.commandcode` as JSON text.
pub const TABLES: &str = r#"{"commandcode":{"baseUrl":"https://api.commandcode.ai/alpha/generate","format":"commandcode","forceStream":true,"headers":{"User-Agent":"cli","x-command-code-version":"1.88.5","x-cli-environment":"production","x-cli-surface":"cli","x-taste-learning":"false"}}}"#;
