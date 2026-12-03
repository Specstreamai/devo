//! SpecStream web search over its REST API with a bearer API key.

use devo_config::ResolvedLocalWebSearchConfig;
use serde::Deserialize;
use serde_json::Value;

use super::{SearchResultLine, format_results};
use crate::contracts::ToolCallError;

const DEFAULT_SPECSTREAM_BASE_URL: &str = "https://api.specstream.ai/v1/web-search";
const MAX_SPECSTREAM_RESULTS: u32 = 20;

pub(super) async fn search(
    config: &ResolvedLocalWebSearchConfig,
    query: &str,
    max_results: u32,
    network_proxy: Option<String>,
    network_no_proxy: Option<String>,
) -> Result<String, ToolCallError> {
    let url = config
        .base_url
        .as_deref()
        .unwrap_or(DEFAULT_SPECSTREAM_BASE_URL);
    let num = max_results.clamp(1, MAX_SPECSTREAM_RESULTS);
    let proxy_config = devo_network_proxy::NetworkProxyConfig {
        proxy_url: network_proxy,
        no_proxy: network_no_proxy,
    };
    let client = devo_network_proxy::build_client_config(&proxy_config).map_err(|error| {
        ToolCallError::ExecutionFailed(format!("Failed to create HTTP client: {error}"))
    })?;
    let response = client
        .get(url)
        .bearer_auth(&config.api_key)
        .query(&[
            ("q", query.to_string()),
            ("num", num.to_string()),
            ("speed", "fast".to_string()),
        ])
        .send()
        .await
        .map_err(|error| {
            ToolCallError::ExecutionFailed(format!("SpecStream search failed: {error}"))
        })?;
    let status = response.status();
    let text = response.text().await.map_err(|error| {
        ToolCallError::ExecutionFailed(format!("SpecStream search response read failed: {error}"))
    })?;
    if !status.is_success() {
        let message = serde_json::from_str::<SpecStreamErrorResponse>(&text)
            .ok()
            .and_then(|body| body.error)
            .and_then(|error| error.message)
            .filter(|message| !message.trim().is_empty())
            .unwrap_or(text);
        return Err(ToolCallError::ExecutionFailed(format!(
            "SpecStream search error ({status}): {message}"
        )));
    }
    let value: Value = serde_json::from_str(&text).map_err(|error| {
        ToolCallError::ExecutionFailed(format!(
            "SpecStream search returned invalid JSON: {error}; body: {text}"
        ))
    })?;
    Ok(format_specstream_results(query, &value))
}

#[derive(Deserialize)]
struct SpecStreamErrorBody {
    message: Option<String>,
}

#[derive(Deserialize)]
struct SpecStreamErrorResponse {
    error: Option<SpecStreamErrorBody>,
}

#[derive(Deserialize)]
struct SpecStreamSource {
    title: Option<String>,
    url: Option<String>,
    snippet: Option<String>,
    highlights: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct SpecStreamData {
    sources: Option<Vec<SpecStreamSource>>,
}

#[derive(Deserialize)]
struct SpecStreamResponse {
    data: Option<SpecStreamData>,
}

/// Formats the `data.sources` list; results live inside `data`, not at the top level.
fn format_specstream_results(query: &str, value: &Value) -> String {
    let parsed = serde_json::from_value::<SpecStreamResponse>(value.clone())
        .unwrap_or(SpecStreamResponse { data: None });
    format_results(
        query,
        parsed
            .data
            .and_then(|data| data.sources)
            .unwrap_or_default()
            .into_iter()
            .filter(|source| {
                source
                    .url
                    .as_deref()
                    .is_some_and(|url| !url.trim().is_empty())
            })
            .map(|source| {
                let snippet = source
                    .snippet
                    .filter(|snippet| !snippet.trim().is_empty())
                    .or_else(|| source.highlights.map(|highlights| highlights.join(" ")));
                SearchResultLine {
                    title: source.title,
                    url: source.url,
                    snippet,
                }
            }),
    )
}

#[cfg(test)]
mod tests;
