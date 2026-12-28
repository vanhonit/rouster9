//! The media half of the engine: `open-sse/handlers/{embeddingsCore,ttsCore,sttCore,
//! imageGenerationCore}.js` and their provider adapters. The network, the clock and the account
//! callbacks are injected ([`net::Net`], [`net::Account`]).
//! Proof: `node --no-warnings rust/testkit/media-diff.mjs`.

pub mod data;
pub mod embeddings;
pub mod errors;
pub mod images;
pub mod model_info;
pub mod net;
pub mod outcome;
pub mod speech;
pub mod systemone;
pub mod transcription;
pub mod voices;
pub mod web;
