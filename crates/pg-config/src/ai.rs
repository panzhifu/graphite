//! AI endpoint helpers that do not belong to the persisted config shape.

use crate::model::AI_PROVIDER_OLLAMA;

/// Whether an AI endpoint needs an API key. Ollama and loopback/OpenAI-compatible
/// local gateways (such as Magpie) work without authentication.
pub fn ai_requires_api_key(provider: &str, base_url: &str) -> bool {
    if provider.trim().eq_ignore_ascii_case(AI_PROVIDER_OLLAMA) {
        return false;
    }
    let url = base_url.trim();
    let authority = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = authority.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = if let Some(rest) = host_port.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or(host_port)
    };
    let host = host.trim().to_ascii_lowercase();
    !(host == "localhost"
        || host == "0.0.0.0"
        || host == "::1"
        || host == "::"
        || host.starts_with("127.")
        || host.ends_with(".localhost"))
}
