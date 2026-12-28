//! Capability-gated host services exposed to WASM plugins.
//!
//! The only host network service in this ABI is `env.web_search`. It is
//! available only when the manifest grants `capabilities.network`. The guest
//! receives a bincode [`PluginToolCallRequest`] and writes back UTF-8 JSON.

use std::collections::BTreeSet;
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const SEARCH_TIMEOUT_SECONDS: u64 = 10;
const MAX_QUERY_CHARS: usize = 500;
const DEFAULT_LIMIT: usize = 5;
const MAX_LIMIT: usize = 10;

/// Bincode payload sent from the guest `tool_call` export to `env.web_search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginToolCallRequest {
    pub tool: String,
    pub arguments: String,
}

/// Run the host search service and return UTF-8 JSON bytes for the guest.
pub(crate) fn web_search_response(request: &[u8], network_enabled: bool) -> Vec<u8> {
    if !network_enabled {
        return error_json("plugin network capability is not enabled");
    }
    let request: PluginToolCallRequest = match bincode::deserialize(request) {
        Ok(request) => request,
        Err(_) => return error_json("invalid plugin tool call request"),
    };
    let arguments: Value = match serde_json::from_str(&request.arguments) {
        Ok(arguments) => arguments,
        Err(error) => return error_json(&format!("invalid tool arguments: {error}")),
    };
    match run_search(&arguments) {
        Ok(result) => serde_json::to_vec(&result)
            .unwrap_or_else(|_| error_json("cannot encode search result")),
        Err(error) => error_json(&error),
    }
}

fn error_json(message: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({"error": message}))
        .unwrap_or_else(|_| br#"{"error":"search failed"}"#.to_vec())
}

fn run_search(arguments: &Value) -> Result<Value, String> {
    let object = arguments
        .as_object()
        .ok_or_else(|| "arguments must be an object".to_owned())?;
    if let Some(key) = object
        .keys()
        .find(|key| !matches!(key.as_str(), "query" | "limit"))
    {
        return Err(format!("unexpected argument `{key}`"));
    }
    let query = object
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|query| !query.is_empty())
        .ok_or_else(|| "`query` must be a non-empty string".to_owned())?;
    if query.chars().count() > MAX_QUERY_CHARS {
        return Err(format!("`query` exceeds {MAX_QUERY_CHARS} characters"));
    }
    let limit = match object.get("limit") {
        None | Some(Value::Null) => DEFAULT_LIMIT,
        Some(value) => value
            .as_u64()
            .and_then(|limit| usize::try_from(limit).ok())
            .filter(|limit| (1..=MAX_LIMIT).contains(limit))
            .ok_or_else(|| format!("`limit` must be an integer from 1 to {MAX_LIMIT}"))?,
    };

    let mut last_error = String::from("search request failed");
    for host in ["https://www.bing.com", "https://cn.bing.com"] {
        let url = format!(
            "{host}/search?q={}&setlang=zh-Hans&count={limit}",
            percent_encode(query)
        );
        match fetch_page(&url) {
            Ok(html) => match parse_bing_results(&html, query, limit) {
                Ok(results) => return Ok(results),
                Err(error) => last_error = error,
            },
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

fn fetch_page(url: &str) -> Result<String, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(SEARCH_TIMEOUT_SECONDS))
        .user_agent("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124 Safari/537.36")
        .build();
    let response = agent
        .get(url)
        .set("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8")
        .call()
        .map_err(|error| format!("search request failed: {error}"))?;
    response
        .into_string()
        .map_err(|error| format!("search response decode failed: {error}"))
}

fn percent_encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len() * 3);
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn strip_markup(input: &str) -> String {
    static TAGS: OnceLock<Regex> = OnceLock::new();
    let tags = TAGS.get_or_init(|| Regex::new(r"(?is)<[^>]+>").expect("valid tag regex"));
    let stripped = tags.replace_all(input, " ");
    decode_entities(&stripped)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn decode_entities(input: &str) -> String {
    static NUMERIC: OnceLock<Regex> = OnceLock::new();
    let numeric = NUMERIC.get_or_init(|| {
        Regex::new(r"&#(?:x([0-9a-fA-F]+)|([0-9]+));").expect("valid entity regex")
    });
    let decoded = numeric.replace_all(input, |captures: &regex::Captures<'_>| {
        let code = captures
            .get(1)
            .and_then(|value| u32::from_str_radix(value.as_str(), 16).ok())
            .or_else(|| {
                captures
                    .get(2)
                    .and_then(|value| value.as_str().parse().ok())
            });
        code.and_then(char::from_u32)
            .map(|ch| ch.to_string())
            .unwrap_or_else(|| {
                captures
                    .get(0)
                    .map_or_else(String::new, |value| value.as_str().to_owned())
            })
    });
    decoded
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&#x2F;", "/")
        .replace("&#x2f;", "/")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
        .replace("&ensp;", " ")
        .replace("&emsp;", " ")
        .replace("&thinsp;", " ")
        .replace("&middot;", "·")
        .replace("&mdash;", "—")
        .replace("&ndash;", "–")
        .replace("&hellip;", "…")
        .replace("&amp;", "&")
}

fn truncate_chars(value: &str, limit: usize) -> String {
    let mut out: String = value.chars().take(limit).collect();
    if value.chars().count() > limit {
        out.push('…');
    }
    out
}

fn find_result_marker(html: &str, from: usize) -> Option<usize> {
    let mut search = from;
    while let Some(relative) = html.get(search..)?.find("b_algo") {
        let index = search + relative;
        let next = html.as_bytes().get(index + "b_algo".len()).copied();
        if matches!(
            next,
            None | Some(b'"' | b'\'' | b' ' | b'\t' | b'\n' | b'\r' | b'>')
        ) {
            return Some(index);
        }
        search = index + "b_algo".len();
    }
    None
}

/// Parse Bing result blocks into a stable JSON response.
pub fn parse_bing_results(html: &str, query: &str, limit: usize) -> Result<Value, String> {
    static LINK: OnceLock<Regex> = OnceLock::new();
    static PARAGRAPH: OnceLock<Regex> = OnceLock::new();
    let link_re = LINK.get_or_init(|| {
        Regex::new(r#"(?is)<h2[^>]*>.*?<a[^>]*href="([^"]+)"[^>]*>(.*?)</a>"#)
            .expect("valid link regex")
    });
    let paragraph_re =
        PARAGRAPH.get_or_init(|| Regex::new(r"(?is)<p[^>]*>(.*?)</p>").expect("valid p regex"));

    let mut results = Vec::new();
    let mut seen = BTreeSet::new();
    let mut offset = 0;
    while results.len() < limit {
        let Some(start) = find_result_marker(html, offset) else {
            break;
        };
        let next = find_result_marker(html, start + "b_algo".len()).unwrap_or(html.len());
        let chunk = &html[start..next];
        offset = next;
        let Some(captures) = link_re.captures(chunk) else {
            continue;
        };
        let url = decode_entities(captures.get(1).map_or("", |match_| match_.as_str()));
        if url.is_empty() || !seen.insert(url.clone()) {
            continue;
        }
        let title = strip_markup(captures.get(2).map_or("", |match_| match_.as_str()));
        if title.is_empty() {
            continue;
        }
        let snippet = paragraph_re
            .captures(chunk)
            .and_then(|captures| captures.get(1))
            .map_or_else(String::new, |match_| strip_markup(match_.as_str()));
        results.push(json!({
            "title": truncate_chars(&title, 200),
            "url": url,
            "snippet": truncate_chars(&snippet, 400),
        }));
    }
    if results.is_empty() {
        return Err("no search results parsed from Bing response".into());
    }
    Ok(json!({
        "provider": "bing",
        "query": query,
        "count": results.len(),
        "results": results,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
      <li class="b_algo" data-id="">
        <h2><a href="https://rust-lang.org/" target="_blank">Rust Programming <strong>Language</strong></a></h2>
        <div class="b_caption"><p class="b_lineclamp2">Rust is blazingly fast &amp; memory-efficient.<a class="b_algoReadMore" href="/more"></a></p></div>
      </li>
      <li class="b_algo">
        <h2><a href="https://doc.rust-lang.org/book/">The Rust Book</a></h2>
        <p>Learn Rust with examples.</p>
      </li>
    "#;

    #[test]
    fn parses_titles_urls_and_snippets() {
        let value = parse_bing_results(SAMPLE, "rust", 5).unwrap();
        assert_eq!(value["provider"], "bing");
        assert_eq!(value["count"], 2);
        assert_eq!(value["results"][0]["url"], "https://rust-lang.org/");
        assert_eq!(value["results"][0]["title"], "Rust Programming Language");
        assert_eq!(
            value["results"][0]["snippet"],
            "Rust is blazingly fast & memory-efficient."
        );
        assert_eq!(value["results"][1]["title"], "The Rust Book");
    }

    #[test]
    fn validates_query_and_limit_before_network() {
        let request = |arguments: Value| {
            bincode::serialize(&PluginToolCallRequest {
                tool: "plugin.web-search.search".into(),
                arguments: arguments.to_string(),
            })
            .unwrap()
        };
        let denied = web_search_response(&request(json!({"query": "rust"})), false);
        assert!(
            String::from_utf8(denied)
                .unwrap()
                .contains("network capability")
        );
        let empty = web_search_response(&request(json!({"query": " "})), true);
        assert!(String::from_utf8(empty).unwrap().contains("non-empty"));
        let too_many = web_search_response(&request(json!({"query": "x", "limit": 99})), true);
        assert!(String::from_utf8(too_many).unwrap().contains("limit"));
        let extra = web_search_response(&request(json!({"query": "x", "api_key": "secret"})), true);
        assert!(String::from_utf8(extra).unwrap().contains("unexpected"));
    }

    #[test]
    fn decodes_named_and_numeric_entities() {
        let decoded = decode_entities("a&ensp;&#0183;&ensp;&#x2F;&amp;b");
        assert_eq!(decoded, "a · /&b");
    }

    #[test]
    fn encodes_search_queries() {
        assert_eq!(
            percent_encode("rust 编程&x=1"),
            "rust%20%E7%BC%96%E7%A8%8B%26x%3D1"
        );
    }
}
