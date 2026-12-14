//! The Rust port of `open-sse/rtk/registry.js`.

#![forbid(unsafe_code)]

use serde_json::{Value, json};

/// Port of `resolveFilter` (`open-sse/rtk/registry.js:38`).
pub fn resolve_filter(_name: Value) -> Result<Value, String> {
    Ok(Value::Null)
}

/// Port of `allFilters` (`open-sse/rtk/registry.js:42`).
pub fn all_filters() -> Result<Value, String> {
    Ok(json!({
        "git-diff": {"$function": "gitDiff"},
        "git-status": {"$function": "gitStatus"},
        "git-log": {"$function": "gitLog"},
        "grep": {"$function": "grep"},
        "find": {"$function": "find"},
        "dedup-log": {"$function": "dedupLog"},
        "ls": {"$function": "ls"},
        "tree": {"$function": "tree"},
        "smart-truncate": {"$function": "smartTruncate"},
        "read-numbered": {"$function": "readNumbered"},
        "search-list": {"$function": "searchList"},
        "pytest": {"$function": "pytest"},
        "go-test": {"$function": "goTest"}
    }))
}
