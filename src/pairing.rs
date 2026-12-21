use crate::api::{ApiError, BridgeApi, PairPoll, PairStartResponse};
use anyhow::{bail, Context, Result};
use std::time::{Duration, Instant};

/// Poll `/api/bridge/device/pair/poll` every `interval` seconds until the user
/// approves the code, the code expires, or the deadline passes.
///
/// `sleep` is injected so tests can drive the loop without waiting.
pub fn poll_pairing<F: FnMut(Duration)>(
    api: &BridgeApi,
    start: &PairStartResponse,
    mut sleep: F,
) -> Result<String> {
    let interval = Duration::from_secs(start.interval.max(1));
    let deadline = Instant::now() + Duration::from_secs(start.expires_in.max(1));
    loop {
        if Instant::now() >= deadline {
            bail!("Pairing expired. Run `reconmint-bridge pair` again to get a new code.");
        }
        sleep(interval);
        match api.pair_poll(&start.device_code) {
            Ok(response) => match response.outcome() {
                Some(PairPoll::Pending) => continue,
                Some(PairPoll::Approved(token)) => return Ok(token),
                Some(PairPoll::Expired) => {
                    bail!("Pairing code expired. Run `reconmint-bridge pair` again to get a new code.")
                }
                None => bail!(
                    "ReconMint returned an unexpected pairing status: {:?}",
                    response.status
                ),
            },
            Err(err) => {
                let status = err
                    .downcast_ref::<ApiError>()
                    .and_then(|api_err| api_err.status);
                let transient = match status {
                    None => true,
                    Some(code) => code == 429 || code >= 500,
                };
                if transient {
                    eprintln!("Pairing poll failed ({err}); retrying...");
                    continue;
                }
                return Err(err).context("Pairing poll failed");
            }
        }
    }
}

/// Open `url` in the user's default browser. Windows-only by design: the bridge
/// targets Windows CAs; other platforms just print the URL.
#[cfg(windows)]
pub fn open_browser(url: &str) -> bool {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    let safe_url = url
        .replace('"', "%22")
        .replace(['\r', '\n'], "")
        .trim()
        .to_string();
    if safe_url.is_empty() {
        return false;
    }
    let mut command = Command::new("cmd");
    command.args(["/C", "start", ""]);
    command.raw_arg(format!("\"{safe_url}\""));
    command.spawn().is_ok()
}

#[cfg(not(windows))]
pub fn open_browser(_url: &str) -> bool {
    false
}
