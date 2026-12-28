//! `resolveSmartChoice` (src/sse/services/systemoneRouter.js): which member of a smart combo suits
//! a request. Every failure is `null`: the combo then keeps its normal order.
use nr_media::systemone;

use super::*;
use crate::units::nr_chat_handler::has_own_proxy;

pub(in crate::units) async fn choose(
    database: &Arc<Database>,
    body: &Value,
    models: &[String],
    own_router: &Value,
) -> Value {
    match ask(database, body, models, own_router).await {
        Ok(route) => route,
        Err(reason) => {
            console::warn("COMBO", &format!("smart-router: {reason}"));
            Value::Null
        }
    }
}

async fn ask(
    database: &Arc<Database>,
    body: &Value,
    models: &[String],
    own_router: &Value,
) -> Result<Value, String> {
    let failed = |stop: Stop| match stop {
        Stop::Failed(reason) => reason,
        Stop::Answer(_) => "refused".to_owned(),
    };
    let Some(question) = systemone::question(body, models)? else {
        return Ok(Value::Null);
    };
    let name = systemone::router_model(own_router);
    let wanted = name.clone();
    let (info, strategies) = on_db(database, move |db| {
        let info = nr_chat_seams::get_model_info(db, &wanted)?;
        let settings = nr_chat_seams::get_settings(db)?;
        Ok((info, settings["providerStrategies"].clone()))
    })
    .await
    .map_err(failed)?;
    let Some(provider) = info["provider"].as_str() else {
        return Err(format!("unrecognized router model \"{name}\""));
    };
    let model = info["model"].as_str().unwrap_or(&name);
    let (selected, used) = next_account(database, provider, model, &[], None)
        .await
        .map_err(failed)?;
    if selected.is_null() || nr_jsw::truthy(&selected["allRateLimited"]) {
        return Err(format!("no account available for {provider}"));
    }
    // Proxy pools are not ported: going out directly would show the user's address.
    if has_own_proxy(&used["providerSpecificData"]) || has_pool(&strategies[provider]) {
        return Err(format!("{provider} must use a proxy, which is not ported"));
    }
    let net = LiveNet::new().map_err(failed)?;
    let decision = systemone::decide(&question, provider, model, &used, &net);
    let limit = Duration::from_millis(systemone::ROUTER_TIMEOUT_MS);
    tokio::time::timeout(limit, decision)
        .await
        .map_err(|_| format!("timed out after {}ms", systemone::ROUTER_TIMEOUT_MS))?
}

/// auth.js:82-91: the pool of a provider that needs no account is in the settings.
fn has_pool(strategy: &Value) -> bool {
    let rotates = strategy["rotateStrategy"]
        .as_str()
        .is_some_and(|name| !name.is_empty() && name != "none");
    rotates || has_own_proxy(strategy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pool_in_the_settings_is_seen() {
        for strategy in [
            json!({"proxyPoolId": "pool"}),
            json!({"rotateStrategy": "round-robin"}),
        ] {
            assert!(has_pool(&strategy), "{strategy}");
        }
        for strategy in [
            Value::Null,
            json!({}),
            json!({"proxyPoolId": "__none__", "rotateStrategy": "none"}),
        ] {
            assert!(!has_pool(&strategy), "{strategy}");
        }
    }
}
