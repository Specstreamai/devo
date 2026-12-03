use devo_config::{LocalWebSearchProviderKind, ResolvedLocalWebSearchConfig};
use pretty_assertions::assert_eq;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::{format_specstream_results, search};
use crate::contracts::ToolCallError;

struct CapturedRequest {
    request_line: String,
    authorization: Option<String>,
}

async fn spawn_server(
    status_line: &'static str,
    response_body: Value,
) -> (String, tokio::task::JoinHandle<CapturedRequest>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test server");
    let addr = listener.local_addr().expect("local addr");
    let handle = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept request");
        let mut bytes = Vec::new();
        let mut buffer = [0; 1024];
        while !bytes.windows(4).any(|window| window == b"\r\n\r\n") {
            let count = socket.read(&mut buffer).await.expect("read request");
            if count == 0 {
                break;
            }
            bytes.extend_from_slice(&buffer[..count]);
        }
        let headers = String::from_utf8_lossy(&bytes).to_string();
        let response_body = response_body.to_string();
        let response = format!(
            "HTTP/1.1 {status_line}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{response_body}",
            response_body.len()
        );
        socket
            .write_all(response.as_bytes())
            .await
            .expect("write response");
        CapturedRequest {
            request_line: headers.lines().next().unwrap_or_default().to_string(),
            authorization: headers.lines().skip(1).find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("authorization")
                    .then(|| value.trim().to_string())
            }),
        }
    });

    (format!("http://{addr}/v1/web-search"), handle)
}

fn config(base_url: String) -> ResolvedLocalWebSearchConfig {
    ResolvedLocalWebSearchConfig {
        provider_id: "specstream".to_string(),
        kind: LocalWebSearchProviderKind::SpecStream,
        api_key: "specstream-key".to_string(),
        base_url: Some(base_url),
        max_results: Some(1),
    }
}

#[tokio::test]
async fn search_request_matches_api_shape() {
    let (base_url, capture) = spawn_server(
        "200 OK",
        json!({
            "data": {
                "sources": [
                    {
                        "url": "https://example.com/messi",
                        "title": "Lionel Messi",
                        "snippet": "Lionel Messi is an Argentine footballer.",
                        "published": "2024-06-01",
                        "highlights": []
                    }
                ]
            }
        }),
    )
    .await;

    let text = search(
        &config(base_url),
        "who is Leo Messi?",
        1,
        /*network_proxy*/ None,
        /*network_no_proxy*/ Some("127.0.0.1".to_string()),
    )
    .await
    .expect("SpecStream search should succeed");
    let request = capture.await.expect("capture request");

    assert_eq!(
        text,
        "Search results for: who is Leo Messi?\n\n1. [Lionel Messi](https://example.com/messi)\nSnippet: Lionel Messi is an Argentine footballer.\n"
    );
    assert_eq!(
        request.request_line,
        "GET /v1/web-search?q=who+is+Leo+Messi%3F&num=1&speed=fast HTTP/1.1"
    );
    assert_eq!(
        request.authorization,
        Some("Bearer specstream-key".to_string())
    );
}

#[tokio::test]
async fn search_caps_num_at_twenty() {
    let (base_url, capture) = spawn_server("200 OK", json!({"data": {"sources": []}})).await;

    search(
        &config(base_url),
        "rust",
        50,
        /*network_proxy*/ None,
        /*network_no_proxy*/ Some("127.0.0.1".to_string()),
    )
    .await
    .expect("SpecStream search should succeed");
    let request = capture.await.expect("capture request");

    assert_eq!(
        request.request_line,
        "GET /v1/web-search?q=rust&num=20&speed=fast HTTP/1.1"
    );
}

#[tokio::test]
async fn search_error_surfaces_error_message() {
    let (base_url, capture) = spawn_server(
        "402 Payment Required",
        json!({
            "error": {
                "code": "insufficient_credit",
                "message": "Out of credit.",
                "details": {}
            }
        }),
    )
    .await;

    let error = search(
        &config(base_url),
        "rust",
        1,
        /*network_proxy*/ None,
        /*network_no_proxy*/ Some("127.0.0.1".to_string()),
    )
    .await
    .expect_err("SpecStream search should fail");
    capture.await.expect("capture request");

    let ToolCallError::ExecutionFailed(message) = error else {
        panic!("expected execution failure, got {error:?}")
    };
    assert_eq!(
        message,
        "SpecStream search error (402 Payment Required): Out of credit."
    );
}

#[test]
fn results_read_sources_inside_data() {
    let text = format_specstream_results(
        "search api",
        &json!({
            "data": {
                "sources": [
                    {
                        "url": "https://example.com/a",
                        "title": "First",
                        "snippet": null,
                        "published": null,
                        "highlights": ["One.", "Two."]
                    },
                    {
                        "title": "No URL",
                        "snippet": "Skipped."
                    },
                    {
                        "url": "https://example.com/b",
                        "title": "Second",
                        "snippet": "Second snippet.",
                        "published": "2025-01-02",
                        "highlights": ["Ignored."]
                    }
                ]
            }
        }),
    );

    assert_eq!(
        text,
        "Search results for: search api\n\n1. [First](https://example.com/a)\nSnippet: One. Two.\n\n2. [Second](https://example.com/b)\nSnippet: Second snippet.\n"
    );
}

#[test]
fn results_ignore_top_level_sources() {
    let text = format_specstream_results(
        "search api",
        &json!({
            "sources": [
                {
                    "url": "https://example.com/a",
                    "title": "Top level",
                    "snippet": "Not read."
                }
            ]
        }),
    );

    assert_eq!(text, "Search results for: search api\n");
}
