//! HTTP fetching: a plain GET with a timeout and retries. This is the
//! live check behind every `verified` status — no login, no account,
//! no form submission, discovery only.

use std::time::Duration;

/// Outcome of fetching one URL.
#[derive(Debug, Clone)]
pub struct FetchOutcome {
    /// HTTP status code, 0 if the request never got a response.
    pub status: u16,
    /// Response body (empty on error).
    pub body: String,
    /// Error text when the request failed outright (DNS, timeout, TLS...).
    pub error: Option<String>,
}

impl FetchOutcome {
    pub fn failed(error: &str) -> Self {
        FetchOutcome {
            status: 0,
            body: String::new(),
            error: Some(error.to_string()),
        }
    }

    pub fn is_success(&self) -> bool {
        self.error.is_none() && self.status == 200
    }
}

fn build_client(timeout_secs: u64) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .user_agent("bidscout/0.1 (Copper Consulting Agency; procurement-site discovery)")
        .build()
        .map_err(|e| format!("cannot build HTTP client: {}", e))
}

/// GET `url` with up to 3 attempts and backoff (1s, 2s). A 4xx/5xx
/// response is returned as-is (not retried — the server answered);
/// transport errors are retried.
pub async fn fetch(url: &str, timeout_secs: u64) -> FetchOutcome {
    let client = match build_client(timeout_secs) {
        Ok(c) => c,
        Err(e) => return FetchOutcome::failed(&e),
    };
    let mut last_error = String::new();
    for attempt in 1..=3 {
        match client.get(url).send().await {
            Ok(resp) => {
                let status = resp.status().as_u16();
                match resp.text().await {
                    Ok(body) => {
                        return FetchOutcome {
                            status,
                            body,
                            error: None,
                        }
                    }
                    Err(e) => {
                        return FetchOutcome::failed(&format!("cannot read response body: {}", e))
                    }
                }
            }
            Err(e) => {
                last_error = format!("{}", e);
                if attempt < 3 {
                    tokio::time::sleep(Duration::from_secs(attempt)).await;
                }
            }
        }
    }
    FetchOutcome::failed(&format!("request failed after 3 attempts: {}", last_error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unreachable_host_returns_error_not_panic() {
        // Port 1 on localhost refuses immediately: fast, no DNS, no net.
        let out = fetch("http://127.0.0.1:1/", 5).await;
        assert!(!out.is_success());
        assert!(out.error.is_some());
        assert_eq!(out.status, 0);
    }
}
