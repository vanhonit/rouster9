//! Runs the cases of rust/testkit/codex-signin-diff.mjs through the Rust sign-in.
use nr_auth::codex_login::{account, exchange_form};
use nr_auth::oauth::{ExchangeParameters, OAuthConfig, OAuthSessions};
use nr_xlate_shared::providers_registry::provider_oauth_entry;
use serde_json::{Value, json};

fn main() {
    let mut args = std::env::args().skip(1);
    let (input, output) = (args.next().expect("input"), args.next().expect("output"));
    let input: Value =
        serde_json::from_str(&std::fs::read_to_string(input).expect("read")).expect("json");
    let text = |key: &str| input[key].as_str().expect("text").to_owned();
    let entry = provider_oauth_entry("codex");
    let config = OAuthConfig::from_registry("codex", &entry, &text("redirectUri")).expect("config");
    let url = OAuthSessions::new().begin(&config, "probe").expect("url");
    let form = exchange_form(&ExchangeParameters {
        token_url: config.token_url.clone(),
        client_id: config.client_id.clone(),
        code: text("code"),
        redirect_uri: text("redirectUri"),
        code_verifier: text("codeVerifier"),
    });
    let now = input["now"].as_i64().expect("now");
    let rows: Vec<Value> = input["answers"]
        .as_array()
        .expect("answers")
        .iter()
        .map(|tokens| {
            account(tokens, now, nr_db::js::iso_string)
                .unwrap_or_else(|error| json!({"refused": error}))
        })
        .collect();
    let result = json!({"url": url, "tokenUrl": config.token_url, "form": form, "rows": rows});
    std::fs::write(output, result.to_string()).expect("write");
}
