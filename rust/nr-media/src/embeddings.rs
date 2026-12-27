//! Port of `open-sse/handlers/embeddingsCore.js` and `open-sse/handlers/embeddingProviders/`.

mod adapters;
mod models;

use serde_json::{Value, json};

use nr_jsw::{parse, props, stringify, truthy};

use crate::errors::{self, JsError};
use crate::net::{Account, Net, Reply, Request};
use crate::outcome::{MediaResponse, Outcome, Payload, Thrown};

/// `handleEmbeddingsCore({ body, modelInfo: { provider, model }, credentials, ... })`.
/// `credentials` is changed in place by a token refresh, as in the original.
pub async fn handle<N: Net, A: Account>(
    body: &Value,
    provider: &str,
    model: &str,
    credentials: &mut Value,
    net: &N,
    account: &A,
) -> Result<Outcome, Thrown> {
    let input = js_read(body, "input")?;
    if !truthy(&input) {
        return Ok(errors::create_error_result(
            400,
            "Missing required field: input",
        ));
    }
    if !input.is_string() && !input.is_array() {
        return Ok(errors::create_error_result(
            400,
            "input must be a string or array of strings",
        ));
    }

    let Some(adapter) = adapters::get(provider) else {
        return Ok(errors::create_error_result(
            400,
            &format!("Provider '{provider}' does not support embeddings."),
        ));
    };

    // A model that declares extra request params resolves it once, so the retry below
    // reuses the same payload.
    let input_type = models::resolve_declared_input_type(provider, model, body);

    // buildUrl / buildHeaders / buildBody ran in one try: a configuration mistake is a
    // 400 with the reason in it.
    let built = match adapters::build_request(
        &adapter,
        model,
        credentials,
        &input,
        body,
        input_type.as_deref(),
    ) {
        Ok(built) => built,
        Err(message) => {
            return Ok(errors::create_error_result(
                400,
                &format!("[{provider}/{model}] {message}"),
            ));
        }
    };
    let payload = stringify(&built.body);

    // The first fetch carries the connect timeout; the retry after a refresh sends none.
    let mut first = Request::post(built.url, built.headers, payload.clone());
    first.timeout_ms = Some(fetch_connect_timeout_ms());
    let mut reply = match net.fetch(first).await {
        Ok(reply) => reply,
        Err(error) => {
            let message = errors::format_provider_error(&JsError::from_fetch(&error), &json!(502));
            return Ok(errors::create_error_result(502, &message));
        }
    };

    if reply.status == 401 || reply.status == 403 {
        let retry = Retry {
            adapter: &adapter,
            model,
            input: &input,
            body,
            input_type: input_type.as_deref(),
            payload: &payload,
        };
        refresh_and_retry(&retry, credentials, net, account, &mut reply).await?;
    }

    if !reply.ok() {
        let (status, message) = errors::parse_upstream_error(&mut reply).await;
        let formatted =
            errors::format_provider_error(&JsError::with_message(message), &json!(status));
        return Ok(errors::create_error_result(status, &formatted));
    }

    let text = match reply.text().await {
        Ok(text) => text,
        Err(_) => {
            return Ok(errors::create_error_result(
                502,
                &format!("Invalid JSON response from {provider}"),
            ));
        }
    };
    let Some(response_body) = parse(&text) else {
        return Ok(errors::create_error_result(
            502,
            &format!("Invalid JSON response from {provider}"),
        ));
    };

    account.succeeded().await;

    // A normalize error is NOT caught by the source: it leaves as a rejection.
    let normalized = adapters::normalize(&adapter, &response_body, model)?;
    let usage = js_read(&normalized, "usage")?;
    let usage = if truthy(&usage) { Some(usage) } else { None };

    Ok(Outcome::Done {
        response: json_response(stringify(&normalized)),
        usage,
    })
}

/// The 401/403 branch of the core, bundled to keep the parameter list short.
struct Retry<'a> {
    adapter: &'a adapters::Adapter,
    model: &'a str,
    input: &'a Value,
    body: &'a Value,
    input_type: Option<&'a str>,
    payload: &'a str,
}

/// `refreshWithRetry` through [`Account::refresh`], `Object.assign` of the new
/// credentials and one more fetch of the same body without a timeout. A refresh that
/// gives nothing, or a failing retry, keeps the first answer.
async fn refresh_and_retry<N: Net, A: Account>(
    retry: &Retry<'_>,
    credentials: &mut Value,
    net: &N,
    account: &A,
    reply: &mut Reply,
) -> Result<(), Thrown> {
    let Some(new_credentials) = account.refresh(credentials).await else {
        // "… | refresh failed" — nothing observable.
        return Ok(());
    };
    // `newCredentials?.accessToken || newCredentials?.apiKey`
    let access = props::opt(&new_credentials, "accessToken");
    let key = props::opt(&new_credentials, "apiKey");
    if !truthy(&access) && !truthy(&key) {
        // "… | refresh failed" — nothing observable.
        return Ok(());
    }
    object_assign(credentials, &new_credentials)?;
    account.refreshed(&new_credentials).await;
    // The same body again, headers and URL built anew, without a timeout. "… | retry
    // after refresh failed" keeps the first answer.
    let Ok(built) = adapters::build_request(
        retry.adapter,
        retry.model,
        credentials,
        retry.input,
        retry.body,
        retry.input_type,
    ) else {
        return Ok(());
    };
    let second = Request::post(built.url, built.headers, retry.payload.to_owned());
    if let Ok(answer) = net.fetch(second).await {
        *reply = answer;
    }
    Ok(())
}

/// `Object.assign(target, source)`: own enumerable keys appended or overwritten in
/// place; a null / undefined target throws, a primitive target is left alone.
fn object_assign(target: &mut Value, source: &Value) -> Result<(), Thrown> {
    if target.is_null() || nr_jsw::is_undefined(target) {
        return Err(Thrown {
            name: "TypeError".to_owned(),
            message: "Cannot convert undefined or null to object".to_owned(),
        });
    }
    let Value::Object(map) = target else {
        return Ok(());
    };
    for (key, value) in nr_jsw::entries(source) {
        map.insert(key, value);
    }
    Ok(())
}

/// `value.key` in strict mode as a [`Thrown`]: the source leaves such reads uncaught.
fn js_read(value: &Value, key: &str) -> Result<Value, Thrown> {
    props::get(value, key).map_err(|error| thrown(&error))
}

/// The `{ name, message }` of a JS error text like `"TypeError: ..."`.
fn thrown(error: &str) -> Thrown {
    match error.split_once(": ") {
        Some((name, message)) => Thrown {
            name: name.to_owned(),
            message: message.to_owned(),
        },
        None => Thrown {
            name: "Error".to_owned(),
            message: error.to_owned(),
        },
    }
}

/// `FETCH_CONNECT_TIMEOUT_MS` of `open-sse/config/runtimeConfig.js` (envMs, default 60s).
fn fetch_connect_timeout_ms() -> u64 {
    let raw = std::env::var("FETCH_CONNECT_TIMEOUT_MS").ok();
    nr_xlate_shared::config_runtime_config::env_ms(raw.as_deref(), 60_000.0) as u64
}

/// The 200 envelope of the source: `new Response(JSON.stringify(normalized), { headers })`.
fn json_response(body: String) -> MediaResponse {
    MediaResponse {
        status: 200,
        headers: errors::client_headers(),
        body: Payload::Bytes(body.into_bytes()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::FetchError;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    /// A scripted provider: every fetch pops the next answer and records the request.
    struct FakeNet {
        steps: Mutex<VecDeque<Result<FakeStep, FetchError>>>,
        sent: Mutex<Vec<Request>>,
    }

    /// One scripted upstream answer.
    enum FakeStep {
        Reply(u16, Vec<u8>),
    }

    impl FakeNet {
        fn new(steps: Vec<Result<FakeStep, FetchError>>) -> Self {
            Self {
                steps: Mutex::new(steps.into()),
                sent: Mutex::default(),
            }
        }

        fn sent(&self) -> Vec<Request> {
            self.sent.lock().unwrap().clone()
        }
    }

    impl Net for FakeNet {
        async fn fetch(&self, request: Request) -> Result<Reply, FetchError> {
            if let Ok(mut sent) = self.sent.lock() {
                sent.push(request);
            }
            let step = self
                .steps
                .lock()
                .ok()
                .and_then(|mut steps| steps.pop_front());
            match step {
                Some(Ok(FakeStep::Reply(status, bytes))) => Ok(Reply {
                    status,
                    headers: vec![("content-type".to_owned(), "application/json".to_owned())],
                    body: Box::pin(futures_util::stream::iter(vec![Ok(bytes)])),
                }),
                Some(Err(error)) => Err(error),
                None => Err(FetchError {
                    name: "Error".to_owned(),
                    message: "no scripted answer left".to_owned(),
                    ..FetchError::default()
                }),
            }
        }

        async fn fetch_guarded(
            &self,
            request: Request,
            _trusted: &str,
            _max_redirects: u64,
        ) -> Result<Reply, FetchError> {
            self.fetch(request).await
        }
        async fn sleep(&self, _ms: u64) {}

        fn now_ms(&self) -> f64 {
            0.0
        }

        fn uuid(&self) -> String {
            String::new()
        }
    }

    /// A scripted account: one refresh answer, plus the callback log.
    struct FakeAccount {
        answers: Mutex<VecDeque<Option<Value>>>,
        refreshed_log: Mutex<Vec<Value>>,
        success_log: Mutex<Vec<()>>,
    }

    impl FakeAccount {
        fn new(answers: Vec<Option<Value>>) -> Self {
            Self {
                answers: Mutex::new(answers.into()),
                refreshed_log: Mutex::default(),
                success_log: Mutex::default(),
            }
        }

        fn refreshed(&self) -> Vec<Value> {
            self.refreshed_log
                .lock()
                .map(|log| log.clone())
                .unwrap_or_default()
        }

        fn success_count(&self) -> usize {
            self.success_log.lock().map(|log| log.len()).unwrap_or(0)
        }
    }

    impl Account for FakeAccount {
        async fn refresh(&self, _credentials: &Value) -> Option<Value> {
            self.answers
                .lock()
                .ok()
                .and_then(|mut answers| answers.pop_front())
                .flatten()
        }

        async fn refreshed(&self, credentials: &Value) {
            if let Ok(mut log) = self.refreshed_log.lock() {
                log.push(credentials.clone());
            }
        }

        async fn succeeded(&self) {
            if let Ok(mut log) = self.success_log.lock() {
                log.push(());
            }
        }
    }

    fn json_reply(status: u16, body: Value) -> Result<FakeStep, FetchError> {
        Ok(FakeStep::Reply(
            status,
            nr_jsw::stringify(&body).into_bytes(),
        ))
    }

    fn header(name: &str, value: &str) -> (String, String) {
        (name.to_owned(), value.to_owned())
    }

    /// A 401 answered with refreshable credentials: the second request carries the new
    /// key, the same body, and no timeout; `refreshed` ran once.
    #[tokio::test]
    async fn refresh_after_a_401_resends_with_the_new_credentials() {
        let net = FakeNet::new(vec![
            json_reply(401, json!({ "error": { "message": "bad key" } })),
            json_reply(
                200,
                json!({
                    "object": "list",
                    "data": [],
                    "usage": { "prompt_tokens": 1, "total_tokens": 2 },
                }),
            ),
        ]);
        let account = FakeAccount::new(vec![Some(json!({ "accessToken": "***" }))]);
        let mut credentials = json!({ "apiKey": "***" });
        let body = json!({ "model": "openai/embed-1", "input": "hello" });

        let outcome = handle(&body, "openai", "embed-1", &mut credentials, &net, &account)
            .await
            .unwrap();

        let sent = net.sent();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].method, "POST");
        assert_eq!(
            sent[0].headers,
            vec![
                header("Content-Type", "application/json"),
                header("Authorization", "Bearer ***"),
            ]
        );
        assert_eq!(sent[0].timeout_ms, Some(fetch_connect_timeout_ms()));
        assert_eq!(
            sent[1].headers,
            vec![
                header("Content-Type", "application/json"),
                header("Authorization", "Bearer ***"),
            ]
        );
        assert_eq!(sent[1].timeout_ms, None);
        assert_eq!(sent[1].body, sent[0].body);
        assert_eq!(sent[1].url, sent[0].url);
        assert_eq!(account.refreshed(), vec![json!({ "accessToken": "***" })]);
        assert_eq!(account.success_count(), 1);
        assert_eq!(
            credentials,
            json!({ "apiKey": "***", "accessToken": "***" })
        );
        let Outcome::Done { response, usage } = outcome else {
            panic!("expected a Done outcome");
        };
        assert_eq!(response.status, 200);
        assert_eq!(
            usage,
            Some(json!({ "prompt_tokens": 1, "total_tokens": 2 }))
        );
    }

    /// A refresh without credentials — `None` or nothing truthy to send — keeps the
    /// first 401 and never calls `refreshed`.
    #[tokio::test]
    async fn a_refresh_without_credentials_keeps_the_first_answer() {
        for answer in [None, Some(json!({})), Some(json!({ "other": 1 }))] {
            let net = FakeNet::new(vec![json_reply(
                401,
                json!({ "error": { "message": "bad key" } }),
            )]);
            let account = FakeAccount::new(vec![answer]);
            let mut credentials = json!({ "apiKey": "***" });
            let body = json!({ "input": "hello" });

            let outcome = handle(&body, "openai", "embed-1", &mut credentials, &net, &account)
                .await
                .unwrap();

            let Outcome::Failed { status, error, .. } = outcome else {
                panic!("expected a Failed outcome");
            };
            assert_eq!(status, 401);
            assert_eq!(error, "[401]: bad key");
            assert_eq!(net.sent().len(), 1);
            assert!(account.refreshed().is_empty());
        }
    }

    /// A second fetch that fails: the first 401 is answered, but `refreshed` already ran.
    #[tokio::test]
    async fn a_failing_retry_answers_with_the_first_response() {
        let net = FakeNet::new(vec![
            json_reply(401, json!({ "error": { "message": "bad key" } })),
            Err(FetchError {
                name: "TypeError".to_owned(),
                message: "fetch failed".to_owned(),
                ..FetchError::default()
            }),
        ]);
        let account = FakeAccount::new(vec![Some(json!({ "apiKey": "***" }))]);
        let mut credentials = json!({ "apiKey": "***" });
        let body = json!({ "input": "hello" });

        let outcome = handle(&body, "openai", "embed-1", &mut credentials, &net, &account)
            .await
            .unwrap();

        assert_eq!(net.sent().len(), 2);
        assert_eq!(account.refreshed(), vec![json!({ "apiKey": "***" })]);
        let Outcome::Failed { status, error, .. } = outcome else {
            panic!("expected a Failed outcome");
        };
        assert_eq!(status, 401);
        assert_eq!(error, "[401]: bad key");
    }

    /// A 403 also triggers the refresh, and the answer bodies are re-encoded through
    /// JSON.stringify rather than passed through as text.
    #[tokio::test]
    async fn a_403_refreshes_and_the_body_is_re_encoded() {
        let net = FakeNet::new(vec![
            json_reply(403, json!({ "error": { "message": "no seat" } })),
            json_reply(200, json!({ "embedding": { "values": [1.0] } })),
        ]);
        let account = FakeAccount::new(vec![Some(json!({ "accessToken": "***" }))]);
        let mut credentials = json!({});
        let body = json!({ "input": "hello" });

        let outcome = handle(
            &body,
            "gemini",
            "gemini-embedding-001",
            &mut credentials,
            &net,
            &account,
        )
        .await
        .unwrap();

        let sent = net.sent();
        assert_eq!(sent.len(), 2);
        let Outcome::Done { response, usage } = outcome else {
            panic!("expected a Done outcome");
        };
        assert_eq!(response.status, 200);
        let text = String::from_utf8(match response.body {
            Payload::Bytes(bytes) => bytes,
            Payload::Stream(_) => panic!("expected bytes"),
        })
        .unwrap();
        assert_eq!(
            text,
            r#"{"object":"list","data":[{"object":"embedding","index":0,"embedding":[1]}],"model":"gemini-embedding-001","usage":{"prompt_tokens":0,"total_tokens":0}}"#
        );
        assert_eq!(usage.unwrap()["prompt_tokens"], json!(0));
    }
}
