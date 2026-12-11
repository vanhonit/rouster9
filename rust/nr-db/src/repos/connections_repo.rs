//! Port of `src/lib/db/repos/connectionsRepo.js`.
use super::Ctx;
use crate::error::Result;
use crate::{
    helpers::{parse_json, stringify_json},
    js,
};
use serde_json::{Map, Value, json};

const OPTIONAL: &[&str] = &[
    "displayName",
    "email",
    "globalPriority",
    "defaultModel",
    "accessToken",
    "refreshToken",
    "expiresAt",
    "tokenType",
    "scope",
    "projectId",
    "apiKey",
    "testStatus",
    "lastTested",
    "lastError",
    "lastErrorAt",
    "rateLimitedUntil",
    "expiresIn",
    "errorCode",
    "consecutiveUseCount",
    "idToken",
    "lastRefreshAt",
];

fn val(v: &Value, k: &str) -> Value {
    js::get_undefined(v, k)
}
fn obj(entries: impl IntoIterator<Item = (String, Value)>) -> Value {
    Value::Object(entries.into_iter().collect())
}
// connectionsRepo.js:35-50
fn row_conn(row: &Value) -> Value {
    if row.is_null() {
        return Value::Null;
    }
    let extra = parse_json(js::get(row, "data"), &json!({}));
    // Preserve JS order: spread, then id..priority,isActive,createdAt,updatedAt.
    let mut r = extra;
    for (k, source) in [
        ("id", "id"),
        ("provider", "provider"),
        ("authType", "authType"),
        ("name", "name"),
        ("email", "email"),
        ("priority", "priority"),
    ] {
        js::set(&mut r, k, js::get(row, source).clone());
    }
    js::set(
        &mut r,
        "isActive",
        json!(js::get(row, "isActive") == &json!(1) || js::get(row, "isActive") == &json!(true)),
    );
    js::set(&mut r, "createdAt", js::get(row, "createdAt").clone());
    js::set(&mut r, "updatedAt", js::get(row, "updatedAt").clone());
    r
}
// connectionsRepo.js:52-65
fn conn_row(c: &Value) -> Value {
    let reserved = [
        "id",
        "provider",
        "authType",
        "name",
        "email",
        "priority",
        "isActive",
        "createdAt",
        "updatedAt",
    ];
    let mut rest = Map::new();
    for (k, v) in js::entries(c) {
        if !reserved.contains(&k.as_str()) {
            rest.insert(k, v);
        }
    }
    obj([
        ("id".into(), val(c, "id")),
        ("provider".into(), val(c, "provider")),
        ("authType".into(), val(c, "authType")),
        (
            "name".into(),
            if js::get(c, "name").is_null() {
                Value::Null
            } else {
                js::get(c, "name").clone()
            },
        ),
        (
            "email".into(),
            if js::is_undefined(&js::get_undefined(c, "email")) {
                Value::Null
            } else {
                js::get(c, "email").clone()
            },
        ),
        (
            "priority".into(),
            if js::get(c, "priority").is_null() {
                Value::Null
            } else {
                js::get(c, "priority").clone()
            },
        ),
        (
            "isActive".into(),
            json!(if js::get(c, "isActive") == &Value::Bool(false) {
                0
            } else {
                1
            }),
        ),
        ("data".into(), stringify_json(&Value::Object(rest))),
        ("createdAt".into(), val(c, "createdAt")),
        ("updatedAt".into(), val(c, "updatedAt")),
    ])
}
// connectionsRepo.js:68-78
fn upsert(db: &crate::adapter::Adapter, c: &Value) -> Result<()> {
    let r = conn_row(c);
    db.run(
        "INSERT INTO providerConnections(id, provider, authType, name, email, priority, isActive, data, createdAt, updatedAt)\n     VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?)\n     ON CONFLICT(id) DO UPDATE SET\n       provider=excluded.provider, authType=excluded.authType, name=excluded.name,\n       email=excluded.email, priority=excluded.priority, isActive=excluded.isActive,\n       data=excluded.data, updatedAt=excluded.updatedAt",
        &[
            val(&r, "id"),
            val(&r, "provider"),
            val(&r, "authType"),
            val(&r, "name"),
            val(&r, "email"),
            val(&r, "priority"),
            val(&r, "isActive"),
            val(&r, "data"),
            val(&r, "createdAt"),
            val(&r, "updatedAt"),
        ],
    )?;
    Ok(())
}
// connectionsRepo.js:15-33 `resetHealthStateOnActivation`
fn reset(existing: &Value, patch: &Value) -> Value {
    if js::get(patch, "testStatus") != &Value::String("active".into()) {
        return patch.clone();
    }
    // `Object.hasOwn(patch, "lastError") ? patch.lastError : null`
    let own_or_null = |key: &str| {
        if js::has_own(patch, key) {
            js::get(patch, key).clone()
        } else {
            Value::Null
        }
    };
    let mut n = js::spread(
        patch,
        &json!({
            "testStatus": "active",
            "lastError": own_or_null("lastError"),
            "lastErrorAt": own_or_null("lastErrorAt"),
            "errorCode": null,
            "rateLimitedUntil": null,
            "backoffLevel": 0,
        }),
    );
    for k in js::keys(existing) {
        if k.starts_with("modelLock_") {
            js::set(&mut n, &k, Value::Null);
        }
    }
    n
}
// connectionsRepo.js:120-133 `reorderInTx`
fn reorder(ctx: &Ctx<'_>, provider: &Value) -> Result<()> {
    let mut list = ctx
        .adapter
        .all(
            "SELECT * FROM providerConnections WHERE provider = ?",
            std::slice::from_ref(provider),
        )?
        .into_iter()
        .map(|r| row_conn(&r))
        .collect::<Vec<_>>();
    list.sort_by(|a, b| {
        let pa = if js::truthy(js::get(a, "priority")) {
            js::to_number(js::get(a, "priority"))
        } else {
            0.0
        };
        let pb = if js::truthy(js::get(b, "priority")) {
            js::to_number(js::get(b, "priority"))
        } else {
            0.0
        };
        if pa != pb {
            return pa.partial_cmp(&pb).unwrap_or(std::cmp::Ordering::Equal);
        }
        let ta = date_num(js::get(a, "updatedAt"));
        let tb = date_num(js::get(b, "updatedAt"));
        tb.partial_cmp(&ta).unwrap_or(std::cmp::Ordering::Equal)
    });
    for (i, c) in list.iter().enumerate() {
        let p = if js::truthy(js::get(c, "priority")) {
            js::to_number(js::get(c, "priority"))
        } else {
            0.0
        };
        if p != (i + 1) as f64 {
            ctx.adapter.run(
                "UPDATE providerConnections SET priority = ? WHERE id = ?",
                &[json!(i + 1), js::get(c, "id").clone()],
            )?;
        }
    }
    Ok(())
}
fn date_num(v: &Value) -> f64 {
    if v.is_null() || js::is_undefined(v) {
        return 0.0;
    }
    if let Some(n) = v.as_f64() {
        return n;
    }
    if let Some(s) = v.as_str() {
        if s.is_empty() {
            return 0.0;
        }
        return s
            .parse::<f64>()
            .or_else(|_| js::parse_iso_ms(s).map(|x| x as f64).ok_or(()))
            .unwrap_or(f64::NAN);
    }
    if v == &Value::Bool(false) {
        return 0.0;
    }
    f64::NAN
}
fn merge(a: &Value, b: &Value) -> Value {
    js::spread(a, b)
}
fn github_name(d: &Value, fallback: &Value) -> Value {
    if js::get(d, "provider") == &json!("github") {
        for k in ["githubLogin", "githubEmail"] {
            let v = js::get(js::get(d, "providerSpecificData"), k);
            if js::truthy(v) {
                return v.clone();
            }
        }
        for k in ["email", "githubName"] {
            let v = if k == "githubName" {
                js::get(js::get(d, "providerSpecificData"), k)
            } else {
                js::get(d, k)
            };
            if js::truthy(v) {
                return v.clone();
            }
        }
    }
    fallback.clone()
}

// connectionsRepo.js:92-103
pub fn get_provider_connections(ctx: &Ctx<'_>, filter: Option<&Value>) -> Result<Value> {
    let no_filter = json!({});
    let f = match filter {
        Some(Value::Null) => {
            return Err(crate::error::Error::named(
                "TypeError",
                "Cannot read properties of null (reading 'provider')",
                json!({}),
            ));
        }
        Some(v) => v,
        None => &no_filter,
    };
    let mut where_ = Vec::new();
    let mut p = Vec::new();
    if js::truthy(js::get(f, "provider")) {
        where_.push("provider = ?");
        p.push(js::get(f, "provider").clone());
    }
    if !js::is_undefined(&js::get_undefined(f, "isActive")) {
        where_.push("isActive = ?");
        p.push(json!(if js::truthy(js::get(f, "isActive")) {
            1
        } else {
            0
        }));
    }
    let sql = format!(
        "SELECT * FROM providerConnections{}",
        if where_.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", where_.join(" AND "))
        }
    );
    let mut a = ctx
        .adapter
        .all(&sql, &p)?
        .into_iter()
        .map(|r| row_conn(&r))
        .collect::<Vec<_>>();
    a.sort_by(|x, y| {
        let p = if js::truthy(js::get(x, "priority")) {
            js::to_number(js::get(x, "priority"))
        } else {
            999.0
        };
        let q = if js::truthy(js::get(y, "priority")) {
            js::to_number(js::get(y, "priority"))
        } else {
            999.0
        };
        p.partial_cmp(&q).unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(Value::Array(a))
}
// connectionsRepo.js:105-109
pub fn get_provider_connection_by_id(ctx: &Ctx<'_>, id: &Value) -> Result<Value> {
    Ok(ctx
        .adapter
        .get(
            "SELECT * FROM providerConnections WHERE id = ?",
            std::slice::from_ref(id),
        )?
        .map(|r| row_conn(&r))
        .unwrap_or(Value::Null))
}

// connectionsRepo.js:135-260
pub fn create_provider_connection(ctx: &Ctx<'_>, data: &Value) -> Result<Value> {
    // Line 137 reads the clock before line 146 reads `data.authType`: a call whose data is
    // `undefined` or `null` still advances the clock before it throws.
    let now = js::iso_string(ctx.clock.new_date());
    if data.is_null() || js::is_undefined(data) {
        let what = if data.is_null() { "null" } else { "undefined" };
        return Err(crate::error::Error::named(
            "TypeError",
            format!("Cannot read properties of {what} (reading 'authType')"),
            json!({}),
        ));
    }
    create_provider_connection_in_tx(ctx, data, now)
}

// connectionsRepo.js:140-257
fn create_provider_connection_in_tx(ctx: &Ctx<'_>, data: &Value, now: String) -> Result<Value> {
    ctx.adapter
        .transaction(|_| create_provider_connection_body(ctx, data, now))
}

fn create_provider_connection_body(ctx: &Ctx<'_>, data: &Value, now: String) -> Result<Value> {
    let iskey = js::get(data, "authType") == &json!("apikey") && js::truthy(js::get(data, "name"));
    let all = if iskey {
        ctx.adapter.all(
            "SELECT * FROM providerConnections WHERE provider = ? AND authType = ? AND name = ?",
            &[
                val(data, "provider"),
                json!("apikey"),
                js::get(data, "name").clone(),
            ],
        )?
    } else {
        ctx.adapter.all(
            "SELECT * FROM providerConnections WHERE provider = ?",
            &[val(data, "provider")],
        )?
    };
    let size = if iskey {
        ctx.adapter
            .get(
                "SELECT COUNT(*) AS n FROM providerConnections WHERE provider = ?",
                &[val(data, "provider")],
            )?
            .map(|r| js::get(&r, "n").as_i64().unwrap_or(0))
            .unwrap_or(all.len() as i64)
    } else {
        all.len() as i64
    };
    let mut existing = None;
    for r in all.iter().map(row_conn) {
        if js::get(data, "authType") == &json!("apikey")
            && js::truthy(js::get(data, "name"))
            && js::get(&r, "authType") == &json!("apikey")
            && js::get(&r, "name") == js::get(data, "name")
        {
            existing = Some(r);
            break;
        }
        if js::get(data, "authType") == &json!("oauth")
            && js::truthy(js::get(data, "email"))
            && js::get(&r, "authType") == &json!("oauth")
            && js::get(&r, "email") == js::get(data, "email")
        {
            if js::get(data, "provider") == &json!("codex") {
                let iw = js::get(js::get(data, "providerSpecificData"), "chatgptAccountId");
                let ew = js::get(js::get(&r, "providerSpecificData"), "chatgptAccountId");
                if !(js::truthy(iw) && js::truthy(ew) && iw == ew) {
                    continue;
                }
            }
            let iu = js::get(js::get(data, "providerSpecificData"), "username");
            let iw = js::get(js::get(data, "providerSpecificData"), "chatgptAccountId");
            let ew = js::get(js::get(&r, "providerSpecificData"), "chatgptAccountId");
            let eu = js::get(js::get(&r, "providerSpecificData"), "username");
            let yes = if js::truthy(iw) || js::truthy(ew) {
                js::truthy(iw) && js::truthy(ew) && iw == ew
            } else if js::truthy(iu) || js::truthy(eu) {
                js::truthy(iu) && js::truthy(eu) && iu == eu
            } else {
                true
            };
            if yes {
                existing = Some(r);
                break;
            }
        }
    }
    if let Some(e) = existing {
        if js::get(data, "allowOverwrite") == &Value::Bool(false) {
            return Err(crate::error::Error::custom(
                "PROVIDER_NAME_CONFLICT",
                format!(
                    "A connection named \"{}\" already exists for provider \"{}\". Pass allowOverwrite: true to replace it.",
                    js::to_string(js::get(&e, "name")),
                    js::to_string(js::get(data, "provider"))
                ),
                json!({"existingId":js::get(&e,"id"),"existingName":js::get(&e,"name")}),
            ));
        }
        let n = merge(&e, &reset(&e, data));
        let mut n = n;
        js::set(&mut n, "updatedAt", Value::String(now));
        upsert(&ctx.adapter, &n)?;
        return Ok(n);
    }
    let name = if js::truthy(js::get(data, "name")) {
        js::get(data, "name").clone()
    } else if js::get(data, "authType") == &json!("oauth")
        || js::get(data, "authType") == &json!("access_token")
    {
        github_name(
            data,
            &Value::String(if js::truthy(js::get(data, "email")) {
                js::to_string(js::get(data, "email"))
            } else {
                format!("Account {}", size + 1)
            }),
        )
    } else {
        Value::Null
    };
    let priority = if js::truthy(js::get(data, "priority")) {
        js::get(data, "priority").clone()
    } else {
        let r = ctx.adapter.get(
            "SELECT MAX(priority) AS m FROM providerConnections WHERE provider = ?",
            &[val(data, "provider")],
        )?;
        json!(
            r.map(|x| {
                let m = js::get(&x, "m");
                if js::truthy(m) { js::to_number(m) } else { 0.0 }
            })
            .unwrap_or(0.0)
                + 1.0
        )
    };
    let mut c = json!({
        "id": ctx.deps.uuid.uuid_v4(),
        "provider": val(data, "provider"),
        "authType": if js::truthy(js::get(data, "authType")) {
            js::get(data, "authType").clone()
        } else {
            json!("oauth")
        },
        "name": name,
        "priority": priority,
        "isActive": if !js::is_undefined(&js::get_undefined(data, "isActive")) {
            js::get(data, "isActive").clone()
        } else {
            json!(true)
        },
        "createdAt": now,
        "updatedAt": now
    });
    for f in OPTIONAL {
        let v = js::get_undefined(data, f);
        if !js::is_undefined(&v) && !v.is_null() {
            js::set(&mut c, f, v)
        }
    }
    if js::truthy(js::get(data, "providerSpecificData"))
        && !js::keys(js::get(data, "providerSpecificData")).is_empty()
    {
        js::set(
            &mut c,
            "providerSpecificData",
            js::get(data, "providerSpecificData").clone(),
        )
    }
    if !js::is_undefined(&js::get_undefined(data, "email")) {
        js::set(&mut c, "email", js::get(data, "email").clone())
    }
    upsert(&ctx.adapter, &c)?;
    Ok(c)
}

pub fn update_provider_connection(ctx: &Ctx<'_>, id: &Value, data: &Value) -> Result<Value> {
    let mut result = Value::Null;
    ctx.adapter.transaction(|_| {
        let row = ctx.adapter.get(
            "SELECT * FROM providerConnections WHERE id = ?",
            std::slice::from_ref(id),
        )?;
        let Some(row) = row else {
            return Ok(());
        };
        let e = row_conn(&row);
        let mut n = merge(&e, &reset(&e, data));
        js::set(
            &mut n,
            "updatedAt",
            Value::String(js::iso_string(ctx.clock.new_date())),
        );
        let provider = js::get(&e, "provider").clone();
        let reorder_needed = !js::is_undefined(&js::get_undefined(data, "priority"));
        upsert(&ctx.adapter, &n)?;
        if reorder_needed {
            reorder(ctx, &provider)?;
        }
        result = n;
        Ok(())
    })?;
    Ok(result)
}
pub fn delete_provider_connection(ctx: &Ctx<'_>, id: &Value) -> Result<Value> {
    let mut result = false;
    ctx.adapter.transaction(|_| {
        let row = ctx.adapter.get(
            "SELECT provider FROM providerConnections WHERE id = ?",
            std::slice::from_ref(id),
        )?;
        let Some(r) = row else {
            return Ok(());
        };
        ctx.adapter.run(
            "DELETE FROM providerConnections WHERE id = ?",
            std::slice::from_ref(id),
        )?;
        reorder(ctx, js::get(&r, "provider"))?;
        result = true;
        Ok(())
    })?;
    Ok(json!(result))
}

pub fn delete_provider_connections_by_provider(ctx: &Ctx<'_>, p: &Value) -> Result<Value> {
    let n = ctx
        .adapter
        .get(
            "SELECT COUNT(*) AS n FROM providerConnections WHERE provider = ?",
            std::slice::from_ref(p),
        )?
        .map(|r| js::get(&r, "n").clone())
        .unwrap_or(json!(0));
    ctx.adapter.run(
        "DELETE FROM providerConnections WHERE provider = ?",
        std::slice::from_ref(p),
    )?;
    Ok(n)
}
// connectionsRepo.js:299-302
pub fn reorder_provider_connections(ctx: &Ctx<'_>, p: &Value) -> Result<Value> {
    ctx.adapter.transaction(|_| reorder(ctx, p))?;
    Ok(js::undefined())
}
pub fn cleanup_provider_connections(ctx: &Ctx<'_>) -> Result<Value> {
    let fields = [
        "displayName",
        "email",
        "globalPriority",
        "defaultModel",
        "accessToken",
        "refreshToken",
        "expiresAt",
        "tokenType",
        "scope",
        "projectId",
        "apiKey",
        "testStatus",
        "lastTested",
        "lastError",
        "lastErrorAt",
        "rateLimitedUntil",
        "expiresIn",
        "consecutiveUseCount",
    ];
    let mut n = 0;
    ctx.adapter.transaction(|_| {
        for row in ctx.adapter.all("SELECT * FROM providerConnections", &[])? {
            let mut c = row_conn(&row);
            let mut dirty = false;
            for f in fields {
                let v = js::get(&c, f);
                if (v.is_null() || js::is_undefined(v)) && js::has_own(&c, f) {
                    js::delete(&mut c, f);
                    n += 1;
                    dirty = true;
                }
            }
            if js::truthy(js::get(&c, "providerSpecificData"))
                && js::keys(js::get(&c, "providerSpecificData")).is_empty()
            {
                js::delete(&mut c, "providerSpecificData");
                n += 1;
                dirty = true;
            }
            if dirty {
                upsert(&ctx.adapter, &c)?;
            }
        }
        Ok(())
    })?;
    Ok(json!(n))
}

pub fn call(ctx: &Ctx<'_>, name: &str, args: &[Value]) -> Option<Result<Value>> {
    let a = |i| args.get(i).filter(|v| !js::is_undefined(v));
    Some(match name {
        "getProviderConnections" => get_provider_connections(ctx, a(0)),
        "getProviderConnectionById" => {
            get_provider_connection_by_id(ctx, args.first().unwrap_or(&js::undefined()))
        }
        "createProviderConnection" => {
            create_provider_connection(ctx, args.first().unwrap_or(&js::undefined()))
        }
        "updateProviderConnection" => update_provider_connection(
            ctx,
            a(0).unwrap_or(&Value::Null),
            a(1).unwrap_or(&Value::Null),
        ),
        "deleteProviderConnection" => {
            delete_provider_connection(ctx, args.first().unwrap_or(&js::undefined()))
        }
        "deleteProviderConnectionsByProvider" => {
            delete_provider_connections_by_provider(ctx, args.first().unwrap_or(&js::undefined()))
        }
        "reorderProviderConnections" => {
            reorder_provider_connections(ctx, args.first().unwrap_or(&js::undefined()))
        }
        "cleanupProviderConnections" => cleanup_provider_connections(ctx),
        _ => return None,
    })
}
