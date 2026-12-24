//! The token savers that run on a request after its translation: Caveman, Ponytail, the custom
//! prompt, Headroom and PXPipe (`open-sse/rtk/`). RTK itself is `nr-rtk-index`.
//!
//! Every saver fails open: on any error the request goes out as it was.
//! Proof: `rust/testkit/token-saver-diff.mjs`.
#![forbid(unsafe_code)]

mod custom;
mod headroom;
mod inject;
mod project;
mod pxpipe;
mod util;

pub use custom::inject_custom_prompt;
pub use headroom::{
    FetchFailure, HeadroomFetch, HeadroomOptions, compress_with_headroom, format_headroom_log,
    format_headroom_size_log, is_headroom_phantom_savings,
};
pub use inject::{inject_caveman, inject_ponytail, inject_system_prompt};
pub use pxpipe::{PxpipeTransform, compress_with_pxpipe, format_pxpipe_log};
