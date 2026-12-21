use crate::config::DEFAULT_API_BASE;
use crate::result::PushResult;
use anyhow::{bail, Context, Result};
use reqwest::blocking::Client;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::time::Duration;

const API_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const API_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// Error returned by ReconMint API calls.
///
/// `status` is set when the server answered with a non-2xx HTTP status so the
/// run loop can react to 401/429 separately from network failures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError {
    pub status: Option<u16>,
    pub message: String,
}

impl ApiError {
    pub fn new(status: Option<u16>, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.status {
            Some(code) => write!(formatter, "HTTP {code}: {}", self.message),
            None => write!(formatter, "{}", self.message),
        }
    }
}

impl std::error::Error for ApiError {}

fn truncate_body(body: &str) -> String {
    let compact = body.trim().chars().take(300).collect::<String>();
    if compact.is_empty() {
        "(empty response)".to_string()
    } else {
        compact
    }
}

fn network_error(err: reqwest::Error, action: &str) -> ApiError {
    let kind = if err.is_timeout() {
        "timed out"
    } else if err.is_connect() {
        "could not connect"
    } else {
        "request failed"
    };
    ApiError::new(None, format!("ReconMint API {action}: {kind}: {err}"))
}

/// Validate and normalize the ReconMint API base URL (no trailing slash).
pub fn normalize_api_base(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    let value = if trimmed.is_empty() {
        DEFAULT_API_BASE
    } else {
        trimmed
    };
    let parsed =
        Url::parse(value).with_context(|| format!("Invalid ReconMint API base URL: {raw}"))?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => bail!("ReconMint API base URL must use http:// or https:// (got {other}://)."),
    }
    if parsed.host_str().is_none() {
        bail!("ReconMint API base URL is missing a hostname.");
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        bail!("ReconMint API base URL must not include credentials.");
    }
    Ok(parsed.as_str().trim_end_matches('/').to_string())
}

#[derive(Debug, Clone, Serialize)]
pub struct PairStartRequest<'a> {
    pub device_name: &'a str,
    pub platform: &'a str,
    pub app_version: &'a str,
}

fn default_expires_in() -> u64 {
    600
}

fn default_interval() -> u64 {
    3
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PairStartResponse {
    pub device_code: String,
    pub user_code: String,
    pub verification_url: String,
    #[serde(default = "default_expires_in")]
    pub expires_in: u64,
    #[serde(default = "default_interval")]
    pub interval: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PairPollResponse {
    pub status: String,
    #[serde(default)]
    pub device_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairPoll {
    Pending,
    Approved(String),
    Expired,
}

impl PairPollResponse {
    /// Decode the poll status; `None` means an unexpected/incomplete response.
    pub fn outcome(&self) -> Option<PairPoll> {
        match self.status.as_str() {
            "pending" => Some(PairPoll::Pending),
            "approved" => self
                .device_token
                .as_deref()
                .map(str::trim)
                .filter(|token| !token.is_empty())
                .map(|token| PairPoll::Approved(token.to_string())),
            "expired" => Some(PairPoll::Expired),
            _ => None,
        }
    }
}

/// Encrypted job package (X25519 + ChaCha20-Poly1305, see crate::crypto).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedPackage {
    #[serde(default)]
    pub ephemeral_public_b64: String,
    #[serde(default)]
    pub nonce_b64: String,
    #[serde(default)]
    pub ciphertext_b64: String,
}

/// One queued Tally push job claimed from ReconMint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    pub job_id: String,
    #[serde(default)]
    pub download_id: String,
    #[serde(default)]
    pub company: String,
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub package_b64: String,
    /// Present when the server encrypted the package to this device's
    /// registered public key; `package_b64` is then empty.
    #[serde(default)]
    pub encrypted_package: Option<EncryptedPackage>,
}

#[derive(Debug, Deserialize)]
struct ClaimResponse {
    #[serde(default)]
    job: Option<Job>,
}

/// One loaded TallyPrime company synced for convert-page prefill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanyDetail {
    pub name: String,
    #[serde(default)]
    pub gstin: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeartbeatPayload {
    pub app_version: String,
    pub tally_url: String,
    pub tally_reachable: bool,
    pub companies: Vec<CompanyDetail>,
}

/// Blocking HTTP client for the ReconMint bridge device API.
#[derive(Clone)]
pub struct BridgeApi {
    base_url: String,
    http: Client,
}

impl BridgeApi {
    pub fn new(base_url: &str) -> Result<Self> {
        let base_url = normalize_api_base(base_url)?;
        let http = Client::builder()
            .connect_timeout(API_CONNECT_TIMEOUT)
            .timeout(API_REQUEST_TIMEOUT)
            .user_agent(format!("reconmint-bridge/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .context("Failed to build HTTP client for ReconMint API")?;
        Ok(Self { base_url, http })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    fn endpoint(&self, path: &str) -> String {
        format!("{}/{}", self.base_url, path.trim_start_matches('/'))
    }

    fn job_endpoint(&self, job_id: &str) -> Result<Url, ApiError> {
        let mut url = Url::parse(&format!("{}/", self.base_url))
            .map_err(|err| ApiError::new(None, format!("Invalid API base URL: {err}")))?;
        url.path_segments_mut()
            .map_err(|_| ApiError::new(None, "API base URL cannot be used as a base"))?
            .pop_if_empty()
            .extend(["api", "bridge", "device", "jobs", job_id, "result"]);
        Ok(url)
    }

    fn parse_json<T: serde::de::DeserializeOwned>(
        &self,
        status: reqwest::StatusCode,
        body: &str,
        what: &str,
    ) -> Result<T, ApiError> {
        if !status.is_success() {
            return Err(ApiError::new(Some(status.as_u16()), truncate_body(body)));
        }
        serde_json::from_str(body)
            .map_err(|err| ApiError::new(None, format!("Invalid JSON in {what} response: {err}")))
    }

    /// Step 1 of pairing: ask ReconMint for a device code + user code.
    pub fn pair_start(&self, device_name: &str, app_version: &str) -> Result<PairStartResponse> {
        let url = self.endpoint("/api/bridge/device/pair/start");
        let request = PairStartRequest {
            device_name,
            platform: "windows",
            app_version,
        };
        let response = self
            .http
            .post(&url)
            .json(&request)
            .send()
            .map_err(|err| network_error(err, "pair start"))?;
        let status = response.status();
        let body = response.text().unwrap_or_default();
        let parsed: PairStartResponse = self.parse_json(status, &body, "pair start")?;
        if parsed.device_code.trim().is_empty()
            || parsed.user_code.trim().is_empty()
            || parsed.verification_url.trim().is_empty()
        {
            bail!("ReconMint pair start response is missing required fields.");
        }
        Ok(parsed)
    }

    /// Step 2 of pairing: poll until the user approves or the code expires.
    pub fn pair_poll(&self, device_code: &str) -> Result<PairPollResponse> {
        let url = self.endpoint("/api/bridge/device/pair/poll");
        let response = self
            .http
            .post(&url)
            .json(&serde_json::json!({ "device_code": device_code }))
            .send()
            .map_err(|err| network_error(err, "pair poll"))?;
        let status = response.status();
        let body = response.text().unwrap_or_default();
        let parsed: PairPollResponse = self.parse_json(status, &body, "pair poll")?;
        Ok(parsed)
    }

    /// Claim the next queued job, or `Ok(None)` when the queue is empty (HTTP 204).
    pub fn claim_job(&self, device_token: &str) -> std::result::Result<Option<Job>, ApiError> {
        let url = self.endpoint("/api/bridge/device/jobs/claim");
        let response = self
            .http
            .post(&url)
            .bearer_auth(device_token)
            .json(&serde_json::json!({}))
            .send()
            .map_err(|err| network_error(err, "claim"))?;
        let status = response.status();
        if status.as_u16() == 204 {
            return Ok(None);
        }
        let body = response.text().unwrap_or_default();
        if !status.is_success() {
            return Err(ApiError::new(Some(status.as_u16()), truncate_body(&body)));
        }
        if body.trim().is_empty() {
            return Ok(None);
        }
        let parsed: ClaimResponse = serde_json::from_str(&body)
            .map_err(|err| ApiError::new(None, format!("Invalid claim response JSON: {err}")))?;
        match parsed.job {
            None => Ok(None),
            Some(job) if job.job_id.trim().is_empty() => Err(ApiError::new(
                None,
                "Claim response contained a job without job_id".to_string(),
            )),
            Some(job) => Ok(Some(job)),
        }
    }

    /// Register this device's X25519 public key for encrypted job delivery.
    pub fn register_public_key(&self, device_token: &str, public_key_b64: &str) -> Result<()> {
        let url = self.endpoint("/api/bridge/device/public-key");
        let response = self
            .http
            .post(&url)
            .bearer_auth(device_token)
            .json(&serde_json::json!({ "public_key_b64": public_key_b64 }))
            .send()
            .map_err(|err| network_error(err, "public key register"))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().unwrap_or_default();
            return Err(ApiError::new(Some(status.as_u16()), truncate_body(&body)).into());
        }
        Ok(())
    }

    /// Report the TallyPrime push result for a claimed job.
    pub fn submit_result(
        &self,
        device_token: &str,
        job_id: &str,
        result: &PushResult,
    ) -> Result<()> {
        let url = self.job_endpoint(job_id)?;
        let response = self
            .http
            .post(url)
            .bearer_auth(device_token)
            .json(result)
            .send()
            .map_err(|err| network_error(err, "result submit"))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().unwrap_or_default();
            return Err(ApiError::new(Some(status.as_u16()), truncate_body(&body)).into());
        }
        Ok(())
    }

    /// Best-effort device heartbeat with local TallyPrime reachability + companies.
    pub fn heartbeat(&self, device_token: &str, payload: &HeartbeatPayload) -> Result<()> {
        let url = self.endpoint("/api/bridge/device/heartbeat");
        let response = self
            .http
            .post(&url)
            .bearer_auth(device_token)
            .json(payload)
            .send()
            .map_err(|err| network_error(err, "heartbeat"))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().unwrap_or_default();
            return Err(ApiError::new(Some(status.as_u16()), truncate_body(&body)).into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_api_base_urls() {
        assert_eq!(
            normalize_api_base("https://reconmint.in/").unwrap(),
            "https://reconmint.in"
        );
        assert_eq!(
            normalize_api_base("http://127.0.0.1:8123/").unwrap(),
            "http://127.0.0.1:8123"
        );
        assert_eq!(
            normalize_api_base("  ").unwrap(),
            DEFAULT_API_BASE.to_string()
        );
        assert!(normalize_api_base("ftp://reconmint.in").is_err());
        assert!(normalize_api_base("http://user:pass@reconmint.in").is_err());
        assert!(normalize_api_base("not a url").is_err());
    }

    #[test]
    fn decodes_pair_poll_statuses() {
        let pending: PairPollResponse = serde_json::from_str(r#"{"status":"pending"}"#).unwrap();
        assert_eq!(pending.outcome(), Some(PairPoll::Pending));

        let approved: PairPollResponse =
            serde_json::from_str(r#"{"status":"approved","device_token":"rmb_abc"}"#).unwrap();
        assert_eq!(
            approved.outcome(),
            Some(PairPoll::Approved("rmb_abc".to_string()))
        );

        let expired: PairPollResponse = serde_json::from_str(r#"{"status":"expired"}"#).unwrap();
        assert_eq!(expired.outcome(), Some(PairPoll::Expired));

        let approved_missing_token: PairPollResponse =
            serde_json::from_str(r#"{"status":"approved"}"#).unwrap();
        assert_eq!(approved_missing_token.outcome(), None);

        let unknown: PairPollResponse = serde_json::from_str(r#"{"status":"weird"}"#).unwrap();
        assert_eq!(unknown.outcome(), None);
    }

    #[test]
    fn pair_start_response_defaults_timing_fields() {
        let parsed: PairStartResponse = serde_json::from_str(
            r#"{"device_code":"dev","user_code":"ABCD-1234","verification_url":"https://reconmint.in/connect?code=ABCD-1234"}"#,
        )
        .unwrap();
        assert_eq!(parsed.expires_in, 600);
        assert_eq!(parsed.interval, 3);
    }

    #[test]
    fn job_deserializes_with_defaults() {
        let job: Job = serde_json::from_str(r#"{"job_id":"job-1","package_b64":"AAAA"}"#).unwrap();
        assert_eq!(job.job_id, "job-1");
        assert_eq!(job.company, "");
        assert_eq!(job.filename, "");
        assert_eq!(job.download_id, "");
        assert_eq!(job.encrypted_package, None);
    }

    #[test]
    fn job_deserializes_encrypted_package() {
        let job: Job = serde_json::from_str(
            r#"{"job_id":"j1","package_b64":"","encrypted_package":{"ephemeral_public_b64":"AA==","nonce_b64":"BB==","ciphertext_b64":"CC=="}}"#,
        )
        .unwrap();
        let encrypted = job.encrypted_package.expect("encrypted package");
        assert_eq!(encrypted.ephemeral_public_b64, "AA==");
        assert_eq!(encrypted.nonce_b64, "BB==");
        assert_eq!(encrypted.ciphertext_b64, "CC==");
    }

    #[test]
    fn job_endpoint_percent_encodes_job_id() {
        let api = BridgeApi::new("http://127.0.0.1:9999/").unwrap();
        let url = api.job_endpoint("job 1/2").unwrap();
        assert_eq!(
            url.as_str(),
            "http://127.0.0.1:9999/api/bridge/device/jobs/job%201%2F2/result"
        );
        let url = api.job_endpoint("job-42").unwrap();
        assert_eq!(
            url.as_str(),
            "http://127.0.0.1:9999/api/bridge/device/jobs/job-42/result"
        );
    }
}
