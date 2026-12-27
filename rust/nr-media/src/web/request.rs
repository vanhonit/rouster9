//! Port of `open-sse/handlers/search/callers.js`: the request each search service takes.
//!
//! A deliberate difference (ADR-062): the original sends the account's key to any public address a
//! client names in `provider_options.baseUrl`. Here a client's address is refused when a key would
//! go with it.

use serde_json::{Map, Value, json};

use super::{list, or_empty};
use crate::net::{Body, Request};
use crate::speech::form;

/// `SearchRequestParams`.
pub(super) struct Params<'a> {
    pub query: &'a str,
    pub search_type: &'a str,
    pub max_results: f64,
    pub token: &'a str,
    /// The client's request.
    pub body: &'a Value,
    /// The account's `providerSpecificData`.
    pub account: &'a Value,
    pub now_ms: f64,
}

impl Params<'_> {
    /// A truthy text field of the client's request.
    fn text(&self, name: &str) -> Option<&str> {
        self.body[name].as_str().filter(|text| !text.is_empty())
    }

    fn time_range(&self) -> Option<&str> {
        self.text("time_range").filter(|range| *range != "any")
    }

    fn offset(&self) -> f64 {
        self.body["offset"].as_f64().unwrap_or(0.0).max(0.0)
    }

    fn count(&self) -> String {
        nr_jsw::number_to_string(self.max_results)
    }

    /// `getProviderSetting`: the client's option, else the account's.
    fn setting(&self, name: &str) -> Option<&str> {
        let read = |value| nr_jsw::trim(Value::as_str(value).unwrap_or_default());
        let own = read(&self.body["provider_options"][name]);
        let text = if own.is_empty() {
            read(&self.account[name])
        } else {
            own
        };
        (!text.is_empty()).then_some(text)
    }

    /// `parseDomainFilter`: the wanted sites and the unwanted ones.
    fn domains(&self) -> (Vec<&str>, Vec<&str>) {
        let all = list(&self.body["domain_filter"]).iter();
        let all = all.filter_map(Value::as_str);
        let (out, wanted): (Vec<_>, Vec<_>) = all.partition(|site| site.starts_with('-'));
        (wanted, out.into_iter().map(|site| &site[1..]).collect())
    }

    /// `toPageNumber`.
    fn page(&self) -> Option<String> {
        let page = (self.offset() / self.max_results).floor() + 1.0;
        let paged = self.offset() > 0.0 && self.max_results > 0.0;
        paged.then(|| nr_jsw::number_to_string(page))
    }

    /// The address comes from the request or the account, so it must be a public one.
    pub(super) fn is_overridden(&self, id: &str) -> bool {
        !OWN_ADDRESS.contains(&id) && self.setting("baseUrl").is_some()
    }

    /// `resolveBaseUrl`; the transport checks that another address is public.
    fn base<'a>(&'a self, config: &'a Value) -> Result<&'a str, String> {
        let configured = config["baseUrl"].as_str().unwrap_or_default();
        let Some(wanted) = self.setting("baseUrl") else {
            return Ok(configured.trim_end_matches('/'));
        };
        let scheme = wanted.split_once(':').map(|(name, _)| name.to_lowercase());
        let is_name = |name: &String| {
            name.starts_with(|c: char| c.is_ascii_lowercase())
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
        };
        match scheme.filter(is_name).as_deref() {
            Some("http" | "https") => {}
            Some(other) => return Err(format!("Invalid baseUrl protocol: {other}:")),
            None => return Err(format!("Invalid baseUrl: {wanted}")),
        }
        let by_client = or_empty(self.body["provider_options"]["baseUrl"].clone());
        if by_client
            .as_str()
            .is_some_and(|url| !nr_jsw::trim(url).is_empty())
            && !self.token.is_empty()
        {
            return Err("baseUrl cannot be set in a request that uses a saved key".to_owned());
        }
        Ok(wanted.trim_end_matches('/'))
    }
}

/// These two never take another address.
const OWN_ADDRESS: [&str; 2] = ["desearch", "tinyfish"];
/// The services that read `domain_filter`.
const FILTERS: [&str; 5] = ["exa", "tavily", "linkup", "youcom", "tinyfish"];

/// `Math.min`: `NaN` stays, which `f64::min` drops.
pub(super) fn least(value: f64, most: f64) -> f64 {
    if value.is_nan() {
        value
    } else {
        value.min(most)
    }
}

type Query<'a> = Vec<(&'static str, String)>;

fn put(query: &mut Query<'_>, name: &'static str, value: Option<impl Into<String>>) {
    if let Some(value) = value {
        query.push((name, value.into()));
    }
}

fn put_sites(body: &mut Map<String, Value>, params: &Params<'_>, names: [&str; 2]) {
    let (wanted, unwanted) = params.domains();
    for (name, sites) in names.into_iter().zip([wanted, unwanted]) {
        if !sites.is_empty() {
            body.insert(name.to_owned(), json!(sites));
        }
    }
}

fn get(url: &str, query: &Query<'_>, key: Option<(&str, &str)>) -> Request {
    let pairs: Vec<(&str, &str)> = query.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let mut headers = vec![("Accept", "application/json".to_owned())];
    if let Some((name, value)) = key {
        headers.push((name, value.to_owned()));
    }
    Request {
        method: "GET",
        url: format!("{url}?{}", form(&pairs)),
        headers: super::headers(headers),
        body: Body::None,
        timeout_ms: None,
        refuse_redirects: false,
        public_only: false,
    }
}

fn post(url: &str, body: &Value, key: Option<(&str, String)>) -> Request {
    let mut headers = vec![("Content-Type", "application/json".to_owned())];
    headers.extend(key);
    let body = nr_jsw::stringify(body);
    Request::post(url.to_owned(), super::headers(headers), body)
}

/// `buildSearchRequest`.
pub(super) fn build(id: &str, config: &Value, params: &Params<'_>) -> Result<Request, String> {
    let news = params.search_type == "news";
    let filter = params.text("domain_filter");
    if filter.is_some() && FILTERS.contains(&id) {
        return Err("domainFilter.filter is not a function".to_owned());
    }
    let base = if OWN_ADDRESS.contains(&id) {
        config["baseUrl"].as_str().unwrap_or_default()
    } else {
        params.base(config)?
    };
    let bearer = || Some(("Authorization", format!("Bearer {}", params.token)));
    let (country, language) = (params.text("country"), params.text("language"));
    let lower = country.map(str::to_lowercase);
    let count = &params.max_results;
    let request = match id {
        "serper" => {
            let mut body = json!({"q": params.query, "num": nr_jsw::number(*count)});
            if let Some(country) = lower {
                body["gl"] = json!(country);
            }
            if let Some(language) = language {
                body["hl"] = json!(language);
            }
            let end = if news { "news" } else { "search" };
            let key = ("X-API-Key", params.token.to_owned());
            post(&format!("{base}/{end}"), &body, Some(key))
        }
        "brave-search" => {
            let mut query = vec![("q", params.query.to_owned()), ("count", params.count())];
            put(&mut query, "country", country);
            put(&mut query, "search_lang", language);
            let end = if news { "news" } else { "web" };
            let key = ("X-Subscription-Token", params.token);
            get(&format!("{base}/{end}/search"), &query, Some(key))
        }
        "desearch" => {
            let mut query = vec![("query", params.query.to_owned())];
            let offset = &params.body["offset"];
            if !offset.is_null() {
                let start = offset.as_f64().filter(|at| at.fract() == 0.0);
                let start = start.filter(|at| (0.0..=100.0).contains(at));
                let start = start.ok_or(
                    "Desearch search offset must be an integer between 0 and 100".to_owned(),
                )?;
                query.push(("start", nr_jsw::number_to_string(start)));
            }
            get(base, &query, Some(("Authorization", params.token)))
        }
        "exa" => {
            let mut body = Map::new();
            body.insert("query".to_owned(), json!(params.query));
            body.insert("numResults".to_owned(), nr_jsw::number(*count));
            body.insert("type".to_owned(), json!("auto"));
            body.insert("text".to_owned(), json!(true));
            body.insert("highlights".to_owned(), json!(true));
            put_sites(&mut body, params, ["includeDomains", "excludeDomains"]);
            if news {
                body.insert("category".to_owned(), json!("news"));
            }
            let key = ("x-api-key", params.token.to_owned());
            post(base, &Value::Object(body), Some(key))
        }
        "tavily" => {
            let mut body = Map::new();
            body.insert("query".to_owned(), json!(params.query));
            body.insert("max_results".to_owned(), nr_jsw::number(*count));
            let topic = if news { "news" } else { "general" };
            body.insert("topic".to_owned(), json!(topic));
            put_sites(&mut body, params, ["include_domains", "exclude_domains"]);
            if let Some(country) = country {
                body.insert("country".to_owned(), json!(country));
            }
            post(base, &Value::Object(body), bearer())
        }
        "google-pse" => google(base, params, lower)?,
        "linkup" => post(base, &linkup(params), bearer()),
        "searchapi" => {
            let engine = if news { "google_news" } else { "google" };
            let mut query = vec![
                ("engine", engine.to_owned()),
                ("q", params.query.to_owned()),
                ("api_key", params.token.to_owned()),
            ];
            put(&mut query, "gl", lower);
            put(&mut query, "hl", language);
            put(&mut query, "page", params.page());
            get(base, &query, None)
        }
        "youcom" => youcom(base, params, news),
        "searxng" => {
            let categories = if news { "news" } else { "general" };
            let mut query = vec![
                ("q", params.query.to_owned()),
                ("format", "json".to_owned()),
                ("categories", categories.to_owned()),
            ];
            put(&mut query, "language", language);
            put(&mut query, "time_range", params.time_range());
            put(&mut query, "pageno", params.page());
            let end = if base.ends_with("/search") {
                ""
            } else {
                "/search"
            };
            get(&format!("{base}{end}"), &query, None)
        }
        "xquik" => {
            let kind = params.setting("queryType");
            if kind.is_some_and(|kind| !["Latest", "Top"].contains(&kind)) {
                return Err("Xquik queryType must be Latest or Top".to_owned());
            }
            let mut query = vec![("q", params.query.to_owned()), ("limit", params.count())];
            put(&mut query, "cursor", params.setting("cursor"));
            put(&mut query, "queryType", kind);
            put(&mut query, "language", language);
            get(base, &query, Some(("x-api-key", params.token)))
        }
        "tinyfish" => tinyfish(base, params)?,
        "ollama-search" => {
            let mut body = json!({"query": params.query, "max_results": nr_jsw::number(*count)});
            for (name, value) in [("country", country), ("language", language)] {
                if let Some(value) = value {
                    body[name] = json!(value);
                }
            }
            post(base, &body, bearer())
        }
        "glm" => {
            let id = format!("9r-{}", nr_jsw::number_to_string(params.now_ms));
            let arguments = json!({"search_query": params.query, "count": nr_jsw::number(*count)});
            let body = json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
                "params": {"name": "web_search_prime", "arguments": arguments}});
            post(base, &body, bearer())
        }
        _ => return Err(format!("Invalid request for {id}")),
    };
    Ok(request)
}

fn google(base: &str, params: &Params<'_>, country: Option<String>) -> Result<Request, String> {
    let cx = params.setting("cx");
    let cx = cx.ok_or("Google Programmable Search requires both apiKey and cx")?;
    let mut query = vec![
        ("key", params.token.to_owned()),
        ("cx", cx.to_owned()),
        ("q", params.query.to_owned()),
        (
            "num",
            nr_jsw::number_to_string(least(params.max_results, 10.0)),
        ),
    ];
    put(&mut query, "gl", country);
    put(&mut query, "hl", params.text("language"));
    let since = params.time_range().and_then(|range| match range {
        "day" => Some("d1"),
        "week" => Some("w1"),
        "month" => Some("m1"),
        "year" => Some("y1"),
        _ => None,
    });
    put(&mut query, "dateRestrict", since);
    let start = nr_jsw::number_to_string((params.offset() + 1.0).min(91.0));
    put(
        &mut query,
        "start",
        (params.offset() > 0.0).then_some(start),
    );
    Ok(get(base, &query, None))
}

fn linkup(params: &Params<'_>) -> Value {
    let depth = params.setting("depth");
    let depth = depth.filter(|depth| ["fast", "standard", "deep"].contains(depth));
    let mut body = Map::new();
    body.insert("q".to_owned(), json!(params.query));
    body.insert("depth".to_owned(), json!(depth.unwrap_or("standard")));
    body.insert("outputType".to_owned(), json!("searchResults"));
    body.insert("maxResults".to_owned(), nr_jsw::number(params.max_results));
    put_sites(&mut body, params, ["includeDomains", "excludeDomains"]);
    if let Some(range) = params.time_range() {
        let (from, to) = super::results::range(params.now_ms, range);
        body.insert("fromDate".to_owned(), json!(from));
        body.insert("toDate".to_owned(), json!(to));
    }
    Value::Object(body)
}

fn youcom(base: &str, params: &Params<'_>, news: bool) -> Request {
    let most = nr_jsw::number_to_string(least(params.max_results, 100.0));
    let mut query = vec![("query", params.query.to_owned()), ("count", most)];
    put(&mut query, "freshness", params.time_range());
    if params.offset() > 0.0 && params.max_results > 0.0 {
        let page = (params.offset() / params.max_results).floor().min(9.0);
        query.push(("offset", nr_jsw::number_to_string(page)));
    }
    put(&mut query, "country", params.text("country"));
    put(&mut query, "language", params.text("language"));
    sites(&mut query, params);
    let content = &params.body["content_options"];
    if nr_jsw::truthy(&content["full_page"]) {
        query.push(("livecrawl", if news { "news" } else { "web" }.to_owned()));
        let markdown = content["format"] == "markdown";
        let format = if markdown { "markdown" } else { "html" };
        query.push(("livecrawl_formats", format.to_owned()));
    }
    get(base, &query, Some(("X-API-Key", params.token)))
}

fn sites(query: &mut Query<'_>, params: &Params<'_>) {
    let (wanted, unwanted) = params.domains();
    for (name, sites) in [("include_domains", wanted), ("exclude_domains", unwanted)] {
        put(query, name, (!sites.is_empty()).then(|| sites.join(",")));
    }
}

fn tinyfish(base: &str, params: &Params<'_>) -> Result<Request, String> {
    let kind = params.search_type;
    if !["web", "news", "research_paper"].contains(&kind) {
        return Err("Unsupported TinyFish search type".to_owned());
    }
    let mut query = vec![("query", params.query.to_owned())];
    put(&mut query, "domain_type", (kind != "web").then_some(kind));
    put(&mut query, "location", params.text("country"));
    put(&mut query, "language", params.text("language"));
    sites(&mut query, params);
    let offset = params.offset();
    if offset > 0.0 && offset.fract() == 0.0 {
        if offset >= 110.0 {
            return Err("TinyFish search offset exceeds available pages".to_owned());
        }
        if offset % 10.0 + params.max_results > 10.0 {
            return Err(
                "TinyFish search offset and max_results must fit within one page".to_owned(),
            );
        }
        query.push(("page", nr_jsw::number_to_string((offset / 10.0).floor())));
    }
    Ok(get(base, &query, Some(("X-API-Key", params.token))))
}
