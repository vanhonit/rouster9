//! Safe client-facing provider listing (`src/app/api/providers/client/route.js`).
//! Codex email backfill is intentionally omitted: identity enrichment uses only local data.
use std::collections::BTreeSet;

use axum::extract::{Query, Request};
use axum::http::Uri;
use axum::response::Response;
use serde_json::{Value, json};

use super::nr_manage::{Answer, Refusal, call, finish, serve};
use crate::db::Database;

const USAGE_SUPPORTED: &[&str] = &[
    "antigravity",
    "claude",
    "clinepass",
    "codebuddy-cn",
    "codex",
    "commandcode",
    "cursor",
    "deepseek",
    "gemini-cli",
    "github",
    "glm-cn",
    "glm",
    "grok-cli",
    "groq",
    "kimi",
    "kiro",
    "minimax-cn",
    "minimax",
    "ollama",
    "qoder-cn",
    "opencode-go",
    "opencode-zen",
    "qoder",
    "vercel-ai-gateway",
    "xiaomi-mimo",
    "codebuddy-intl",
    "zed",
    "minimax-code",
    "minimax-code-global",
    "synthetic",
    "opendesign-go",
    "deeprelay",
    "google-ai-plan",
];
const USAGE_APIKEY: &[&str] = &[
    "clinepass",
    "codebuddy-cn",
    "commandcode",
    "deepseek",
    "glm-cn",
    "glm",
    "kimi",
    "kiro",
    "minimax-cn",
    "minimax",
    "ollama",
    "qoder-cn",
    "opencode-go",
    "opencode-zen",
    "qoder",
    "vercel-ai-gateway",
    "xiaomi-mimo",
    "codebuddy-intl",
    "synthetic",
    "opendesign-go",
    "deeprelay",
];
const SAFE_FIELDS: &[&str] = &[
    "id",
    "provider",
    "authType",
    "name",
    "email",
    "displayName",
    "priority",
    "globalPriority",
    "isActive",
    "defaultModel",
    "testStatus",
    "lastError",
    "lastErrorAt",
    "errorCode",
    "expiresAt",
    "lastUsedAt",
    "consecutiveUseCount",
    "createdAt",
    "updatedAt",
];
const SAFE_PSD: &[&str] = &[
    "baseUrl",
    "azureEndpoint",
    "deployment",
    "apiVersion",
    "accountId",
    "region",
    "projectId",
    "resourceUrl",
    "proxyPoolId",
    "connectionProxyEnabled",
    "connectionProxyUrl",
    "connectionNoProxy",
    "githubLogin",
    "githubName",
    "githubEmail",
    "githubUserId",
    "username",
    "firstName",
    "lastName",
    "authMethod",
    "authKind",
    "profileArn",
];

fn eligible(row: &Value) -> bool {
    let provider = row["provider"].as_str().unwrap_or_default();
    USAGE_SUPPORTED.contains(&provider)
        && (row["authType"] == "oauth"
            || provider.starts_with("minimax-code")
            || USAGE_APIKEY.contains(&provider))
}

fn masked(name: &str) -> String {
    if name.encode_utf16().count() > 16
        && !name
            .bytes()
            .any(|b| !b.is_ascii_alphanumeric() && b != b'_' && b != b'-')
        && name.len() >= 32
    {
        format!("{}***", &name[..8])
    } else {
        name.to_owned()
    }
}

fn safe_url(value: &Value) -> Value {
    let Some(text) = value.as_str() else {
        return value.clone();
    };
    let Some((scheme, rest)) = text.split_once("://") else {
        return value.clone();
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.contains('@') {
        return json!(format!(
            "{scheme}://{}{}",
            authority.rsplit('@').next().unwrap_or_default(),
            &rest[authority_end..]
        ));
    }
    value.clone()
}

fn sanitize(row: &Value) -> Value {
    let mut safe = serde_json::Map::new();
    for field in SAFE_FIELDS {
        if let Some(value) = row.get(*field) {
            safe.insert(
                (*field).into(),
                if *field == "name" {
                    value
                        .as_str()
                        .map_or_else(|| value.clone(), |s| json!(masked(s)))
                } else {
                    value.clone()
                },
            );
        }
    }
    if let Some(psd) = row["providerSpecificData"].as_object() {
        let mut selected = serde_json::Map::new();
        for field in SAFE_PSD {
            if let Some(value) = psd.get(*field) {
                let url_like = field.to_ascii_lowercase().contains("url")
                    || *field == "baseUrl"
                    || *field == "azureEndpoint";
                selected.insert(
                    (*field).into(),
                    if url_like {
                        safe_url(value)
                    } else {
                        value.clone()
                    },
                );
            }
        }
        safe.insert("providerSpecificData".into(), Value::Object(selected));
    }
    Value::Object(safe)
}

fn positive(value: Option<&str>, fallback: usize) -> usize {
    value
        .and_then(|s| s.trim_start().parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(fallback)
}

fn list(database: &Database, params: &[(String, String)]) -> Answer {
    let get = |key: &str| {
        params
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
            .filter(|v| !v.is_empty())
    };
    let provider = get("provider").unwrap_or("all");
    let status = get("accountStatus").unwrap_or("all");
    let sort = get("sort").unwrap_or("priority");
    let page = positive(get("page"), 1);
    let size = positive(get("pageSize"), 20).min(500);
    let rows = call(database, "getProviderConnections", &[])?;
    let rows = rows.as_array().cloned().unwrap_or_default();
    let mut eligible_rows: Vec<Value> = rows.iter().filter(|row| eligible(row)).cloned().collect();
    let mut options = BTreeSet::new();
    for row in &eligible_rows {
        if let Some(p) = row["provider"].as_str() {
            options.insert(p.to_owned());
        }
    }
    let eligible_count = eligible_rows.len();
    eligible_rows.retain(|row| provider == "all" || row["provider"] == provider);
    let provider_filtered_count = eligible_rows.len();
    if status == "active" {
        eligible_rows.retain(|r| r["isActive"].as_bool().unwrap_or(true));
    }
    if status == "inactive" {
        eligible_rows.retain(|r| !r["isActive"].as_bool().unwrap_or(true));
    }
    if sort == "provider" {
        eligible_rows.sort_by(|a, b| {
            let pa = a["provider"].as_str().unwrap_or_default();
            let pb = b["provider"].as_str().unwrap_or_default();
            USAGE_SUPPORTED
                .iter()
                .position(|p| *p == pa)
                .unwrap_or(usize::MAX)
                .cmp(
                    &USAGE_SUPPORTED
                        .iter()
                        .position(|p| *p == pb)
                        .unwrap_or(usize::MAX),
                )
                .then_with(|| pa.cmp(pb))
        });
    } else {
        eligible_rows.sort_by(|a, b| {
            let pa = a["priority"].as_i64().unwrap_or(i64::MAX);
            let pb = b["priority"].as_i64().unwrap_or(i64::MAX);
            pa.cmp(&pb).then_with(|| {
                a["provider"]
                    .as_str()
                    .unwrap_or_default()
                    .cmp(b["provider"].as_str().unwrap_or_default())
            })
        });
    }
    let provider_count = eligible_rows.len();
    let pages = provider_count.div_ceil(size).max(1);
    let current = page.min(pages);
    let connections: Vec<Value> = eligible_rows
        .iter()
        .skip((current - 1) * size)
        .take(size)
        .map(sanitize)
        .collect();
    Ok((
        200,
        json!({"connections":connections,"providerOptions":options,"pagination":{"page":current,"pageSize":size,"total":provider_count,"totalPages":pages},"totals":{"eligibleConnections":eligible_count,"providerFilteredConnections":provider_filtered_count}}),
    ))
}

fn run(database: &Database, method: &str, uri: &Uri, _body: &[u8]) -> (u16, Value) {
    let params = Query::<Vec<(String, String)>>::try_from_uri(uri)
        .map(|Query(p)| p)
        .unwrap_or_default();
    let (answer, failure) = if method == "GET" && uri.path() == "/api/providers/client" {
        (list(database, &params), "fetch providers for client")
    } else {
        (Err(Refusal::Status(404, "Not found".into())), "")
    };
    finish(answer, failure)
}

pub async fn handle(req: Request) -> Response {
    serve(req, run).await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mask_and_safe_projection() {
        let row = json!({"name":"abcdefghijklmnopqrstuvwxyz0123456789","provider":"groq","apiKey":"secret","providerSpecificData":{"baseUrl":"https://user:pass@example.test/v1","accountId":"a","sessionToken":"x"}});
        let safe = sanitize(&row);
        assert_eq!(safe["name"], "abcdefgh***");
        assert_eq!(
            safe["providerSpecificData"]["baseUrl"],
            "https://example.test/v1"
        );
        assert!(safe.get("apiKey").is_none());
        assert!(safe["providerSpecificData"].get("sessionToken").is_none());
    }
    #[test]
    fn eligibility_and_active_default() {
        assert!(eligible(
            &json!({"provider":"deepseek","authType":"apikey"})
        ));
        assert!(!eligible(&json!({"provider":"groq","authType":"cookie"})));
        assert!(eligible(&json!({"provider":"codex","authType":"oauth"})));
    }
}
