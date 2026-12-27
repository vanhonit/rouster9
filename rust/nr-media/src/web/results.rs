//! Port of `open-sse/handlers/search/normalizers.js`: one shape for the results of every service.

use nr_jsw::{to_string, truthy};
use serde_json::{Map, Value, json};

use super::{cut, first, length, list, of, or_empty};

/// `{ results, totalResults, pagination }`.
#[derive(Debug, Default)]
pub(super) struct Normalized {
    pub results: Vec<Value>,
    pub total: Value,
    pub pagination: Option<Value>,
}

const DAY_MS: f64 = 86_400_000.0;

/// Days since 1970 of a date; a month or day outside its range runs on, as `setUTCMonth` does.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let (year, month) = (
        year + (month - 1).div_euclid(12),
        (month - 1).rem_euclid(12) + 1,
    );
    let shifted = if month <= 2 { year - 1 } else { year };
    let era = shifted.div_euclid(400);
    let of_era = shifted.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

fn date(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let of_era = days.rem_euclid(146_097);
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let shifted = (5 * of_year + 2) / 153;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year + era * 400 + i64::from(month <= 2);
    (year, month, of_year - (153 * shifted + 2) / 5 + 1)
}

fn day_text(at: i64) -> String {
    let (year, month, day) = date(at);
    format!("{year:04}-{month:02}-{day:02}")
}

/// `new Date(ms).toISOString()`.
pub(super) fn iso(ms: f64) -> String {
    let day = (ms / DAY_MS).floor();
    let rest = (ms - day * DAY_MS) as i64;
    let (hour, minute, second) = (rest / 3_600_000, rest / 60_000 % 60, rest / 1000 % 60);
    let date = day_text(day as i64);
    format!(
        "{date}T{hour:02}:{minute:02}:{second:02}.{:03}Z",
        rest % 1000
    )
}

/// The first and last day of `time_range`, counted back from now.
pub(super) fn range(now_ms: f64, range: &str) -> (String, String) {
    let today = (now_ms / DAY_MS).floor() as i64;
    let (year, month, day) = date(today);
    let from = match range {
        "day" => today - 1,
        "week" => today - 7,
        "month" => days(year, month - 1, day),
        "year" => days(year - 1, month, day),
        _ => today,
    };
    (day_text(from), day_text(today))
}

/// `encodeURIComponent`.
fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// `url.replace(/^https?:\/\/(www\.)?/, "").split("?")[0]`.
fn display(url: &str) -> &str {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    let rest = rest.map_or(url, |rest| rest.strip_prefix("www.").unwrap_or(rest));
    rest.split('?').next().unwrap_or_default()
}

/// `makeResult`; `item` holds the names of the original's second argument.
fn result(id: &str, item: &Value, index: usize, now: &str) -> Value {
    let mut out = Map::new();
    let mut put = |name: &str, value: Value| out.insert(name.to_owned(), value);
    let url = or_empty(item["url"].clone());
    put("title", or_empty(item["title"].clone()));
    put("url", url.clone());
    if let Some(url) = url.as_str().filter(|url| !url.is_empty()) {
        put("display_url", json!(display(url)));
    }
    put("snippet", or_empty(item["snippet"].clone()));
    put("position", json!(index + 1));
    let score = item["score"].as_f64();
    put(
        "score",
        score.map_or(Value::Null, |score| nr_jsw::number(score.clamp(0.0, 1.0))),
    );
    put("published_at", of(item, &["published_at"]));
    put("favicon_url", of(item, &["favicon_url"]));
    let text = &item["full_text"];
    let content = if truthy(text) {
        let format = item["text_format"].as_str().unwrap_or("text");
        let mut content = json!({"format": format, "text": text});
        if let Some(text) = text.as_str() {
            content["length"] = json!(length(text));
        }
        content
    } else {
        Value::Null
    };
    put("content", content);
    put(
        "metadata",
        json!({"author": of(item, &["author"]), "language": null,
            "source_type": of(item, &["source_type"]), "image_url": of(item, &["image_url"])}),
    );
    put(
        "citation",
        json!({"provider": id, "retrieved_at": now, "rank": index + 1}),
    );
    put("provider_raw", Value::Null);
    Value::Object(out)
}

/// `list.join(", ")`.
fn join(values: &[Value]) -> Value {
    let text = |value: &Value| {
        if value.is_null() {
            String::new()
        } else {
            to_string(value)
        }
    };
    json!(values.iter().map(text).collect::<Vec<_>>().join(", "))
}

fn array_or<'a>(value: &'a Value, other: &'a Value) -> &'a [Value] {
    if value.is_array() {
        list(value)
    } else {
        list(other)
    }
}

/// `Number.isFinite(total) ? total : null`, for a count that may be text.
fn count(raw: &Value) -> Value {
    match raw {
        Value::String(_) => nr_jsw::number(nr_jsw::to_number(raw)),
        Value::Number(_) => raw.clone(),
        _ => Value::Null,
    }
}

/// `normalizeSearchResponse`.
pub(super) fn normalize(
    id: &str,
    data: &Value,
    search_type: &str,
    now: &str,
) -> Result<Normalized, String> {
    let news = search_type == "news";
    // The property the original reads first, without a check for `null`.
    let read = match id {
        "serper" | "brave-search" if news => Some("news"),
        "serper" => Some("organic"),
        "brave-search" => Some("web"),
        "exa" | "tavily" | "linkup" | "searxng" => Some("results"),
        "google-pse" => Some("items"),
        "searchapi" => Some("organic_results"),
        "xquik" => Some("tweets"),
        _ => None,
    };
    if let Some(name) = read.filter(|_| data.is_null()) {
        return Err(format!("Cannot read properties of null (reading '{name}')"));
    }
    let glm;
    let items = match id {
        "serper" => list(&data[if news { "news" } else { "organic" }]),
        "brave-search" => list(&brave(data, news)["results"]),
        "desearch" => list(&data["data"]),
        "google-pse" => list(&data["items"]),
        "searchapi" => array_or(&data["organic_results"], &data["top_stories"]),
        "youcom" => list(&data["results"][if news { "news" } else { "web" }]),
        "xquik" => list(&data["tweets"]),
        "ollama-search" => array_or(&data["results"], data),
        "glm" => {
            // MCP envelope: the results are JSON inside a text.
            let text = data["result"]["content"][0]["text"].as_str();
            glm = text.map_or_else(
                || data.clone(),
                |text| nr_jsw::parse(text).unwrap_or(Value::Null),
            );
            if glm["results"].is_array() {
                list(&glm["results"])
            } else {
                array_or(&glm["news"], &glm)
            }
        }
        _ => list(&data["results"]),
    };
    let rows = items.iter().enumerate();
    let results: Vec<Value> = rows
        .map(|(index, item)| result(id, &fields(id, item, search_type), index, now))
        .collect();
    let total = match id {
        "serper" => Some(&data["searchParameters"]["totalResults"])
            .filter(|total| items_listed(data, news) && total.is_number())
            .cloned()
            .unwrap_or(Value::Null),
        "brave-search" if brave(data, news)["results"].is_array() => {
            brave(data, news)["totalCount"].clone()
        }
        "brave-search" | "desearch" | "xquik" => Value::Null,
        "tinyfish" => data["total_results"].clone(),
        "google-pse" => {
            let own = &data["searchInformation"]["totalResults"];
            let asked = &data["queries"]["request"][0]["totalResults"];
            count(if own.is_null() { asked } else { own })
        }
        "searchapi" => {
            let total = count(&data["search_information"]["total_results"]);
            if total.is_null() {
                json!(results.len())
            } else {
                total
            }
        }
        "exa" | "tavily" if !data["results"].is_array() => Value::Null,
        _ => json!(results.len()),
    };
    let pagination = (id == "xquik").then(|| {
        let cursor = data["next_cursor"]
            .as_str()
            .filter(|cursor| !cursor.is_empty());
        json!({"has_more": data["has_next_page"] == true, "next_cursor": cursor})
    });
    Ok(Normalized {
        results,
        total,
        pagination,
    })
}

fn items_listed(data: &Value, news: bool) -> bool {
    data[if news { "news" } else { "organic" }].is_array()
}

fn brave(data: &Value, news: bool) -> &Value {
    match (news, truthy(&data["news"])) {
        (false, _) => &data["web"],
        (true, true) => &data["news"],
        (true, false) => data,
    }
}

/// The second argument of `makeResult` for one item of a service.
fn fields(id: &str, item: &Value, search_type: &str) -> Value {
    let title = &item["title"];
    let url = &item["url"];
    match id {
        "serper" => json!({"title": title, "url": item["link"],
            "snippet": of(item, &["snippet", "description"]), "published_at": item["date"]}),
        "brave-search" => json!({"title": title, "url": url, "snippet": item["description"],
            "published_at": of(item, &["page_age", "age"]),
            "favicon_url": first(&[&item["meta_url"]["favicon"], &item["favicon"]])}),
        "desearch" => json!({"title": title, "url": item["link"], "snippet": item["snippet"]}),
        "exa" => {
            let text = &item["text"];
            let start = json!(cut(text.as_str().unwrap_or_default(), 300));
            json!({"title": title, "url": url,
                "snippet": first(&[&item["highlights"][0], &start]),
                "score": item["score"], "published_at": item["publishedDate"],
                "favicon_url": item["favicon"], "author": item["author"],
                "image_url": item["image"], "full_text": text})
        }
        "tavily" => json!({"title": title, "url": url, "snippet": item["content"],
            "score": item["score"], "published_at": item["published_date"],
            "full_text": item["raw_content"]}),
        "tinyfish" => {
            let authors = &item["authors"];
            let author = if authors.is_array() {
                join(list(authors))
            } else {
                Value::Null
            };
            json!({"title": title, "url": url, "snippet": item["snippet"],
                "published_at": item["date"], "source_type": item["publisher"],
                "author": author})
        }
        "google-pse" => {
            let map = &item["pagemap"];
            json!({"title": title, "url": item["link"], "snippet": item["snippet"],
                "image_url": first(&[&map["cse_image"][0]["src"],
                    &map["cse_thumbnail"][0]["src"], &map["metatags"][0]["og:image"]])})
        }
        "linkup" => json!({"title": of(item, &["name", "title"]), "url": url,
            "snippet": of(item, &["content", "snippet"]),
            "source_type": first(&[&item["type"], &json!("web")]),
            "image_url": of(item, &["image_url", "imageUrl"]), "full_text": item["content"]}),
        "searchapi" => json!({"title": title, "url": item["link"],
            "snippet": of(item, &["snippet", "description"]),
            "published_at": of(item, &["date", "published_at"]),
            "favicon_url": item["favicon"], "author": item["source"],
            "image_url": item["thumbnail"]}),
        "youcom" => youcom(item, search_type),
        "searxng" => {
            let engines = &item["engines"];
            let source = if engines.is_array() {
                join(list(engines))
            } else {
                of(item, &["engine", "category"])
            };
            json!({"title": title, "url": url, "snippet": of(item, &["content", "snippet"]),
                "published_at": of(item, &["publishedDate", "published_date"]),
                "source_type": source, "image_url": of(item, &["thumbnail", "img_src"])})
        }
        "xquik" => xquik(item),
        "ollama-search" => json!({"title": title, "url": url,
            "snippet": of(item, &["content", "snippet"]), "full_text": item["content"],
            "published_at": item["published_at"], "source_type": item["source"]}),
        "glm" => json!({"title": title, "url": of(item, &["link", "url"]),
            "snippet": item["content"],
            "published_at": of(item, &["publish_date", "published_at"]),
            "favicon_url": item["icon"], "source_type": item["media"]}),
        _ => Value::Null,
    }
}

fn youcom(item: &Value, search_type: &str) -> Value {
    let snippet = list(&item["snippets"])
        .iter()
        .find(|value| value.is_string());
    let description = Some(&item["description"]).filter(|text| text.is_string());
    let (text, format) = if item["markdown"].is_string() {
        (&item["markdown"], "markdown")
    } else if item["html"].is_string() {
        (&item["html"], "html")
    } else {
        (&Value::Null, "text")
    };
    json!({"title": item["title"], "url": item["url"], "snippet": snippet.or(description),
        "published_at": item["page_age"], "favicon_url": item["favicon_url"],
        "image_url": item["thumbnail_url"], "source_type": search_type,
        "full_text": text, "text_format": format})
}

fn xquik(item: &Value) -> Value {
    let user = item["author"]["username"].as_str().unwrap_or_default();
    let id = if truthy(&item["id"]) {
        to_string(&item["id"])
    } else {
        String::new()
    };
    let url = match (user, id.as_str()) {
        (_, "") => String::new(),
        ("", id) => format!("https://x.com/i/web/status/{}", encode(id)),
        (user, id) => format!("https://x.com/{}/status/{}", encode(user), encode(id)),
    };
    let author = if user.is_empty() {
        item["author"]["name"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    } else {
        format!("@{user}")
    };
    let title = if author.is_empty() {
        "X post".to_owned()
    } else {
        format!("{author} on X")
    };
    let media = list(&item["media"]).iter().map(|media| &media["mediaUrl"]);
    let text = item["text"].as_str();
    json!({"title": title, "url": url, "snippet": text,
        "published_at": item["createdAt"].as_str(), "author": author,
        "image_url": media.into_iter().find(|url| url.is_string()),
        "source_type": "x_post", "full_text": text})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_run_on_as_in_javascript() {
        let at = |year, month, day| days(year, month, day) as f64 * DAY_MS;
        assert_eq!(iso(1_735_000_000_123.0), "2024-12-24T00:26:40.123Z");
        assert_eq!(range(at(2025, 3, 31), "month").0, "2025-03-03");
        assert_eq!(range(at(2024, 2, 29), "year").0, "2023-03-01");
        assert_eq!(range(at(2025, 1, 5), "week").0, "2024-12-29");
        assert_eq!(range(at(2025, 1, 15), "month").0, "2024-12-15");
    }
}
