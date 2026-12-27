//! What the cases of rust/testkit/media-diff.mjs do not reach: the refresh, the accounts that
//! cannot make images, and that the client's stream does not wait for the provider's end.

use std::collections::VecDeque;
use std::sync::Mutex;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::{StreamExt as _, stream};

use super::*;
use crate::net::{ByteStream, FetchError};

/// `None` is a fetch that fails.
type Step = Option<(u16, ByteStream)>;

struct FakeNet {
    steps: Mutex<VecDeque<Step>>,
    sent: Mutex<Vec<Request>>,
}

impl Net for FakeNet {
    async fn fetch(&self, request: Request) -> Result<Reply, FetchError> {
        self.sent.lock().unwrap().push(request);
        let step = self.steps.lock().unwrap().pop_front().flatten();
        let (status, body) = step.ok_or_else(|| FetchError {
            name: "TypeError".to_owned(),
            message: "fetch failed".to_owned(),
            ..FetchError::default()
        })?;
        Ok(Reply {
            status,
            headers: Vec::new(),
            body,
        })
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
        1_700_000_000_000.0
    }

    fn uuid(&self) -> String {
        "uuid".to_owned()
    }
}

#[derive(Default)]
struct FakeAccount {
    renewed: Option<Value>,
    calls: Mutex<Vec<&'static str>>,
}

impl Account for FakeAccount {
    async fn refresh(&self, _credentials: &Value) -> Option<Value> {
        self.renewed.clone()
    }

    async fn refreshed(&self, _credentials: &Value) {
        self.calls.lock().unwrap().push("refreshed");
    }

    async fn succeeded(&self) {
        self.calls.lock().unwrap().push("succeeded");
    }
}

fn answer(status: u16, body: &Value) -> Step {
    let bytes = stringify(body).into_bytes();
    Some((status, Box::pin(stream::iter([Ok(bytes)]))))
}

fn refusal() -> Step {
    answer(401, &json!({"error": {"message": "expired"}}))
}

fn picture() -> Step {
    answer(200, &json!({"created": 5, "data": [{"b64_json": "AAAA"}]}))
}

async fn run(steps: Vec<Step>, renewed: Option<Value>) -> (u16, Vec<String>, Vec<&'static str>) {
    let net = Arc::new(FakeNet {
        steps: Mutex::new(steps.into()),
        sent: Mutex::default(),
    });
    let account = Arc::new(FakeAccount {
        renewed,
        ..FakeAccount::default()
    });
    let body = json!({"prompt": "a cat"});
    let call = ImageCall {
        body: &body,
        provider: "codex",
        model: "gpt-image-2.5",
        stream_to_client: false,
        binary_output: false,
    };
    let mut credentials = json!({"accessToken": "fake-old"});
    let outcome = handle(call, &mut credentials, &net, &account).await;
    let status = match outcome.unwrap() {
        Outcome::Done { response, .. } => response.status,
        Outcome::Failed { status, .. } => status,
    };
    let sent = net.sent.lock().unwrap();
    let logins = sent.iter().map(|request| request.headers[1].1.clone());
    let calls = account.calls.lock().unwrap().clone();
    (status, logins.collect(), calls)
}

#[tokio::test]
async fn a_refused_login_is_renewed_once_and_used() {
    let renewed = Some(json!({"accessToken": "fake-new"}));
    let (status, logins, calls) = run(vec![refusal(), picture()], renewed).await;
    assert_eq!(status, 200);
    assert_eq!(logins, ["Bearer fake-old", "Bearer fake-new"]);
    assert_eq!(calls, ["refreshed", "succeeded"]);
}

#[tokio::test]
async fn the_first_refusal_stays_when_there_is_nothing_better() {
    for renewed in [None, Some(json!({"accessToken": ""}))] {
        let (status, logins, calls) = run(vec![refusal()], renewed).await;
        assert_eq!((status, logins.len(), calls.len()), (401, 1, 0));
    }
    let renewed = Some(json!({"accessToken": "fake-new"}));
    let (status, logins, calls) = run(vec![refusal(), None], renewed).await;
    assert_eq!((status, logins.len()), (401, 2));
    assert_eq!(calls, ["refreshed"]);
}

#[tokio::test]
async fn the_client_hears_progress_before_the_provider_has_finished() {
    let first = b"event: response.created\ndata: {}\n\n".to_vec();
    // The provider sends one event and then stays silent for ever.
    let upstream = stream::iter([Ok(first)]).chain(stream::pending());
    let net = Arc::new(FakeNet {
        steps: Mutex::new(vec![Some((200, Box::pin(upstream) as ByteStream))].into()),
        sent: Mutex::default(),
    });
    let account = Arc::new(FakeAccount::default());
    let body = json!({"prompt": "a cat", "n": 2});
    let call = ImageCall {
        body: &body,
        provider: "codex",
        model: "gpt-image-2.5",
        stream_to_client: true,
        binary_output: false,
    };
    let outcome = handle(call, &mut json!({}), &net, &account).await.unwrap();
    let Outcome::Done { response, .. } = outcome else {
        panic!("a refusal");
    };
    let Payload::Stream(mut events) = response.body else {
        panic!("not a stream");
    };
    let event = String::from_utf8(events.next().await.unwrap().unwrap()).unwrap();
    assert!(event.starts_with("event: progress\n"), "{event}");
    assert!(account.calls.lock().unwrap().is_empty());
}

fn token(plan: &str) -> String {
    let claims = json!({"https://api.openai.com/auth": {"chatgpt_plan_type": plan}});
    let middle = URL_SAFE_NO_PAD.encode(stringify(&claims));
    ["e30", &middle, "signature"].join(".")
}

#[test]
fn a_free_plan_makes_no_images_and_the_token_wins() {
    let stored = |plan: &str| json!({"chatgptPlanType": plan});
    let allowed = |credentials: Value| can_use_credentials("codex", &credentials);
    assert!(!allowed(json!({"accessToken": token("free")})));
    assert!(!allowed(json!({"idToken": token("free")})));
    assert!(!allowed(json!({"providerSpecificData": stored("free")})));
    assert!(allowed(
        json!({"accessToken": token("plus"), "providerSpecificData": stored("free")})
    ));
    assert!(!allowed(
        json!({"accessToken": token("free"), "providerSpecificData": stored("plus")})
    ));
    assert!(allowed(json!({})));
    assert!(can_use_credentials(
        "openai",
        &json!({"accessToken": token("free")})
    ));
}
