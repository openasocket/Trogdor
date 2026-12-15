//! Read-only loopback Ollama discovery (127.0.0.1:11434 ONLY).
//! Never reads OLLAMA_HOST, never uses proxies/redirects, never spawns ollama, and never runs inference.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

pub const OLLAMA_LOOPBACK_BASE: &str = "http://127.0.0.1:11434";

/// Check whether the `ollama` binary is installed on PATH.
pub fn cli_installed() -> bool {
    crate::profiles::executable_named("ollama").is_ok()
}
const MAX_TAGS_BYTES: usize = 2 * 1024 * 1024;
const MAX_SHOW_BYTES: usize = 512 * 1024;
const MAX_MODELS: usize = 256;
const CONNECT_TIMEOUT: Duration = Duration::from_millis(500);
const REQUEST_TIMEOUT: Duration = Duration::from_millis(1_500);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OllamaModel {
    pub id: String,
    pub size_bytes: Option<u64>,
    pub parameter_size: Option<String>,
    pub quantization: Option<String>,
    /// Real reported context window from `/api/show` (`model_info.*.context_length`), if fetched.
    pub context_length: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OllamaCatalog {
    pub running: bool,
    pub models: Vec<OllamaModel>,
    pub notice: Option<String>,
}

/// Strict allowlist for Ollama model tags (`llama3.2:latest`, `qwen2.5-coder:32b`, `hf.co/org/model:q4`).
pub fn validate_model_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    if bytes.is_empty() || bytes.len() > 128 {
        return false;
    }
    if !bytes[0].is_ascii_alphanumeric() {
        return false;
    }
    if id.contains("..") || id.contains("//") || id.ends_with('/') || id.ends_with('.') {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'/' | b'-'))
}

fn clean_meta(s: &str, max: usize) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

fn loopback_client() -> Result<reqwest::Client, reqwest::Error> {
    crate::credentials::ensure_tls_provider();
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .build()
}

async fn read_bounded(mut resp: reqwest::Response, max_bytes: usize) -> Option<Vec<u8>> {
    if let Some(len) = resp.content_length()
        && len > max_bytes as u64
    {
        return None;
    }
    let mut buf = Vec::with_capacity(4096);
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                if buf.len().saturating_add(chunk.len()) > max_bytes {
                    return None;
                }
                buf.extend_from_slice(&chunk);
            }
            Ok(None) => return Some(buf),
            Err(_) => return None,
        }
    }
}

/// Discover locally installed Ollama models from `http://127.0.0.1:11434/api/tags`.
pub async fn discover() -> OllamaCatalog {
    discover_at(OLLAMA_LOOPBACK_BASE).await
}

async fn discover_at(base_url: &str) -> OllamaCatalog {
    let Ok(client) = loopback_client() else {
        return OllamaCatalog {
            running: false,
            models: vec![],
            notice: Some("Local HTTP client unavailable.".into()),
        };
    };
    let url = format!("{base_url}/api/tags");
    let resp = match client.get(&url).send().await {
        Ok(r) => r,
        Err(_) => {
            return OllamaCatalog {
                running: false,
                models: vec![],
                notice: Some("Ollama not detected on 127.0.0.1:11434.".into()),
            };
        }
    };
    if !resp.status().is_success() {
        return OllamaCatalog {
            running: false,
            models: vec![],
            notice: Some(format!("Ollama returned HTTP {}.", resp.status().as_u16())),
        };
    }
    let Some(body) = read_bounded(resp, MAX_TAGS_BYTES).await else {
        return OllamaCatalog {
            running: true,
            models: vec![],
            notice: Some("Ollama model list exceeded size limit.".into()),
        };
    };
    let Ok(json) = serde_json::from_slice::<Value>(&body) else {
        return OllamaCatalog {
            running: true,
            models: vec![],
            notice: Some("Ollama returned unreadable model metadata.".into()),
        };
    };
    let mut models = Vec::new();
    if let Some(arr) = json.get("models").and_then(Value::as_array) {
        for item in arr.iter().take(MAX_MODELS) {
            let Some(name) = item
                .get("name")
                .or_else(|| item.get("model"))
                .and_then(Value::as_str)
            else {
                continue;
            };
            if !validate_model_id(name) {
                continue;
            }
            let size_bytes = item.get("size").and_then(Value::as_u64);
            let details = item.get("details");
            let parameter_size = details
                .and_then(|d| d.get("parameter_size"))
                .and_then(Value::as_str)
                .map(|s| clean_meta(s, 24))
                .filter(|s| !s.is_empty());
            let quantization = details
                .and_then(|d| d.get("quantization_level"))
                .and_then(Value::as_str)
                .map(|s| clean_meta(s, 24))
                .filter(|s| !s.is_empty());
            models.push(OllamaModel {
                id: name.to_string(),
                size_bytes,
                parameter_size,
                quantization,
                context_length: None,
            });
        }
    }
    models.sort_by(|a, b| a.id.cmp(&b.id));
    models.dedup_by(|a, b| a.id == b.id);
    let notice = models
        .is_empty()
        .then(|| "Ollama is running, but no local models are installed yet.".into());
    OllamaCatalog {
        running: true,
        models,
        notice,
    }
}

/// Lazily query `/api/show` for a single user-selected Ollama model to read its real context length.
pub async fn fetch_context_length(model_id: &str) -> Option<u64> {
    fetch_context_length_at(OLLAMA_LOOPBACK_BASE, model_id).await
}

async fn fetch_context_length_at(base_url: &str, model_id: &str) -> Option<u64> {
    if !validate_model_id(model_id) {
        return None;
    }
    let client = loopback_client().ok()?;
    let url = format!("{base_url}/api/show");
    let resp = client
        .post(&url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(serde_json::json!({ "name": model_id }).to_string())
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body = read_bounded(resp, MAX_SHOW_BYTES).await?;
    let json: Value = serde_json::from_slice(&body).ok()?;
    extract_context_length(&json)
}

pub fn extract_context_length(json: &Value) -> Option<u64> {
    // 1. Check `parameters` for an explicit `num_ctx <N>` override first.
    if let Some(params) = json.get("parameters").and_then(Value::as_str) {
        for line in params.lines() {
            let mut parts = line.split_whitespace();
            if parts.next() == Some("num_ctx")
                && let Some(raw) = parts.next()
                && let Ok(n) = raw.parse::<u64>()
                && (512..=4_194_304).contains(&n)
            {
                return Some(n);
            }
        }
    }
    // 2. Otherwise inspect `model_info` keys ending in `.context_length`.
    if let Some(info) = json.get("model_info").and_then(Value::as_object) {
        for (k, v) in info {
            if k.ends_with(".context_length")
                && let Some(n) = v.as_u64()
                && (512..=4_194_304).contains(&n)
            {
                return Some(n);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn validate_model_id_enforces_strict_allowlist() {
        assert!(validate_model_id("llama3.2:latest"));
        assert!(validate_model_id("qwen2.5-coder:32b"));
        assert!(validate_model_id("hf.co/bartowski/DeepSeek-R1:Q4_K_M"));
        assert!(!validate_model_id(""));
        assert!(!validate_model_id("-flag"));
        assert!(!validate_model_id("model;rm -rf /"));
        assert!(!validate_model_id("model with spaces"));
        assert!(!validate_model_id("model\nnewline"));
        assert!(!validate_model_id("a/../../etc/passwd"));
        assert!(!validate_model_id("a//b"));
        assert!(!validate_model_id("a/"));
        assert!(!validate_model_id("a."));
        assert!(!validate_model_id(&"a".repeat(129)));
    }

    #[test]
    fn extract_context_length_prefers_num_ctx_then_model_info() {
        let info_only = serde_json::json!({
            "model_info": {
                "llama.context_length": 131072
            }
        });
        assert_eq!(extract_context_length(&info_only), Some(131072));

        let overridden = serde_json::json!({
            "parameters": "temperature 0.7\nnum_ctx 16384\n",
            "model_info": {
                "llama.context_length": 131072
            }
        });
        assert_eq!(extract_context_length(&overridden), Some(16384));

        let bogus = serde_json::json!({
            "model_info": { "llama.context_length": 10 }
        });
        assert_eq!(extract_context_length(&bogus), None);
    }

    #[tokio::test]
    async fn loopback_discover_and_show_parse_valid_and_reject_hostile_models() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut req = vec![0u8; 2048];
                let n = sock.read(&mut req).await.unwrap();
                let text = String::from_utf8_lossy(&req[..n]);
                let body = if text.starts_with("GET /api/tags") {
                    r#"{"models":[
                        {"name":"qwen2.5-coder:32b","size":19000000000,"details":{"parameter_size":"32B","quantization_level":"Q4_K_M"}},
                        {"name":"--malicious-flag","size":100},
                        {"name":"llama3.2:latest","size":2000000000}
                    ]}"#
                } else {
                    r#"{"model_info":{"qwen2.context_length":32768}}"#
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
            }
        });

        let base = format!("http://{addr}");
        let cat = discover_at(&base).await;
        assert!(cat.running);
        assert_eq!(cat.models.len(), 2);
        assert_eq!(cat.models[0].id, "llama3.2:latest");
        assert_eq!(cat.models[1].id, "qwen2.5-coder:32b");
        assert_eq!(cat.models[1].parameter_size.as_deref(), Some("32B"));

        let ctx = fetch_context_length_at(&base, "qwen2.5-coder:32b").await;
        assert_eq!(ctx, Some(32_768));
        assert_eq!(fetch_context_length_at(&base, "-bad").await, None);
        server.await.unwrap();
    }
}
