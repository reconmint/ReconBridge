use anyhow::{bail, Context, Result};
use chrono::Local;
use clap::Parser;
use reconmint_bridge::api::{normalize_api_base, BridgeApi, HeartbeatPayload};
use reconmint_bridge::cli::{Cli, Commands};
use reconmint_bridge::config::{config_path, default_device_name, Config};
use reconmint_bridge::job::process_job_package;
use reconmint_bridge::pairing::{open_browser, poll_pairing};
use reconmint_bridge::result::{PhaseResult, PushResult};
use reconmint_bridge::tally::{validate_tally_url, TallyClient, TallyStatus};
use reconmint_bridge::tally_detect::{
    describe_install, detect_tally_install, enable_port_9000_steps, tally_process_running,
};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread::sleep;
use std::time::{Duration, Instant};

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(60);
const EMPTY_CLAIM_SLEEP: Duration = Duration::from_secs(2);

fn main() -> ExitCode {
    let cli = Cli::parse();
    match dispatch(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Error: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn dispatch(cli: Cli) -> Result<()> {
    let path = config_path(cli.config.as_deref());
    let cfg = Config::load(&path)?;
    match cli.command.clone().unwrap_or(Commands::Run) {
        Commands::Run => cmd_run(cli, path, cfg),
        Commands::Pair { force } => cmd_pair(cli, path, cfg, force),
        Commands::Status => cmd_status(cli, path, cfg),
        Commands::Push { zip, company } => cmd_push(cli, path, cfg, &zip, company.as_deref()),
    }
}

fn now_hms() -> String {
    Local::now().format("%H:%M:%S").to_string()
}

/// Exponential backoff capped at `max`.
struct Backoff {
    base: Duration,
    max: Duration,
    current: Option<Duration>,
}

impl Backoff {
    fn new(base: Duration, max: Duration) -> Self {
        Self {
            base: base.min(max),
            max,
            current: None,
        }
    }

    fn next(&mut self) -> Duration {
        let delay = match self.current {
            None => self.base,
            Some(previous) => (previous * 2).min(self.max),
        };
        self.current = Some(delay);
        delay
    }

    fn reset(&mut self) {
        self.current = None;
    }
}

fn effective_api_base(cli: &Cli, cfg: &Config) -> Result<String> {
    normalize_api_base(cli.api_base.as_deref().unwrap_or(&cfg.api_base))
}

fn effective_tally_url(cli: &Cli, cfg: &Config) -> Result<String> {
    validate_tally_url(cli.tally_url.as_deref().unwrap_or(&cfg.tally_url))
}

fn persist_if_changed(cfg: &Config, original: &Config, path: &Path) -> Result<()> {
    if cfg != original {
        cfg.save(path)
            .with_context(|| format!("Failed to save config to {}", path.display()))?;
    }
    Ok(())
}

fn cmd_run(cli: Cli, path: PathBuf, mut cfg: Config) -> Result<()> {
    let original = cfg.clone();
    cfg.api_base = effective_api_base(&cli, &cfg)?;
    cfg.tally_url = effective_tally_url(&cli, &cfg)?;
    if cfg.device_name.trim().is_empty() {
        cfg.device_name = default_device_name();
    }
    persist_if_changed(&cfg, &original, &path)?;

    let api = BridgeApi::new(&cfg.api_base)?;
    let tally = TallyClient::new(&cfg.tally_url)?;

    if !cli.show_console && !cli.no_open {
        // Tray mode: never show the user a command prompt. Pairing opens the
        // browser, so the code does not need the console. (--no-open pairing
        // keeps the console visible so the code can be read.)
        reconmint_bridge::tray::set_console_visible(false);
    }
    if !cfg.is_paired() {
        println!("This PC is not paired with ReconMint yet.");
        perform_pairing(&api, &mut cfg, &path, cli.no_open)?;
    } else {
        // Paired before encryption existed (or registration failed earlier):
        // make sure a keypair exists and the server knows the public key.
        ensure_and_register_device_key(&api, &mut cfg, &path);
    }

    println!("ReconBridge {APP_VERSION} running.");
    println!("  API base  : {}", api.base_url());
    println!("  Tally URL : {}", tally.url());
    println!("  Device    : {}", cfg.device_name);
    let install = detect_tally_install();
    println!("  TallyPrime: {}", describe_install(install.as_ref()));
    // In tray mode the panel starts in the Connecting (Unknown) state and
    // the first heartbeat ping resolves it — don't block the UI on a ping.
    // Console mode keeps the up-front ping + printed guidance.
    if cli.show_console {
        let initial = tally.ping();
        reconmint_bridge::tray::set_status(
            initial.reachable,
            initial.companies.clone(),
            initial.active_company.clone(),
        );
        if !initial.reachable {
            print_enable_port_steps(install.as_ref());
        }
    }
    println!("Waiting for Tally pushes from ReconMint...");
    if cli.show_console {
        println!("Keep this window open. Press Ctrl+C to stop.");
        return run_loop(&api, &tally, &cfg);
    }
    // Tray mode: job loop on a worker thread, tray icon on this thread.
    // The console hides; double-click the tray icon (or Status in its menu)
    // brings it back. Any tray failure falls back to the blocking loop.
    reconmint_bridge::tray::set_console_visible(false);
    let api_thread = api.clone();
    let tally_thread = tally.clone();
    let cfg_thread = cfg.clone();
    std::thread::spawn(move || {
        if let Err(err) = run_loop(&api_thread, &tally_thread, &cfg_thread) {
            eprintln!("ReconBridge run loop stopped: {err:#}");
        }
    });
    let info = reconmint_bridge::tray::PanelInfo {
        device_name: cfg.device_name.clone(),
        api_base: api.base_url().to_string(),
        tally_url: tally.url().to_string(),
        // Panel shows a short label only (no filesystem paths / long strings).
        install_label: match &install {
            Some(i) if !i.version.is_empty() => format!("Installed · {}", i.version),
            Some(_) => "Installed".to_string(),
            None => "Not detected on this PC".to_string(),
        },
        installed: install.is_some(),
        running: tally_process_running(),
        app_version: APP_VERSION.to_string(),
    };
    let tally_refresh = tally.clone();
    match reconmint_bridge::tray::run_tray(info, move || {
        let tally = tally_refresh.clone();
        std::thread::spawn(move || {
            let status = tally.ping();
            reconmint_bridge::tray::set_status(
                status.reachable,
                status.companies.clone(),
                status.active_company.clone(),
            );
        });
    }) {
        Ok(()) => Ok(()),
        Err(err) => {
            reconmint_bridge::tray::set_console_visible(true);
            eprintln!("System tray unavailable ({err:#}); running in console mode. Use --show-console to skip the tray.");
            run_loop(&api, &tally, &cfg)
        }
    }
}

/// Ensure this device has an X25519 keypair and register the public key
/// with the server (idempotent; best effort — jobs fall back to legacy
/// plaintext delivery until registration succeeds).
fn ensure_and_register_device_key(api: &BridgeApi, cfg: &mut Config, path: &Path) {
    if cfg.ensure_device_keypair() {
        if let Err(err) = cfg.save(path) {
            eprintln!("Could not save device encryption key: {err:#}");
        }
    }
    if let Some(public_key_b64) = cfg.device_public_key_b64.clone() {
        if let Err(err) = api.register_public_key(&cfg.device_token, &public_key_b64) {
            eprintln!(
                "Could not register device encryption key (will retry next run): {err:#}"
            );
        }
    }
}

fn perform_pairing(api: &BridgeApi, cfg: &mut Config, path: &Path, no_open: bool) -> Result<()> {
    println!(
        "Starting device pairing with ReconMint ({})...",
        api.base_url()
    );
    let start = api
        .pair_start(&cfg.device_name, APP_VERSION)
        .context("Could not start pairing with ReconMint")?;
    println!();
    println!("Pair this PC with ReconMint:");
    println!("  1. Open: {}", start.verification_url);
    println!("  2. Confirm the code: {}", start.user_code);
    if no_open {
        println!("  (Browser launch skipped; open the URL above manually.)");
    } else if open_browser(&start.verification_url) {
        println!("  (Opened the pairing page in your default browser.)");
    } else {
        println!("  (Open the URL above in a browser to finish pairing.)");
    }
    let token = poll_pairing(api, &start, sleep)?;
    cfg.device_token = token;
    // Fresh pairing = fresh device keypair (old key material is replaced).
    cfg.device_private_key_sealed = None;
    cfg.device_private_key_b64 = None;
    cfg.device_public_key_b64 = None;
    cfg.save(path)
        .with_context(|| format!("Failed to save pairing token to {}", path.display()))?;
    ensure_and_register_device_key(api, cfg, path);
    println!(
        "Paired successfully. Device token saved to {}.",
        path.display()
    );
    for line in reconmint_bridge::signing::self_check_lines() {
        println!("{line}");
    }
    Ok(())
}

fn cmd_pair(cli: Cli, path: PathBuf, mut cfg: Config, force: bool) -> Result<()> {
    let original = cfg.clone();
    cfg.api_base = effective_api_base(&cli, &cfg)?;
    if cli.tally_url.is_some() {
        cfg.tally_url = effective_tally_url(&cli, &cfg)?;
    }
    if cfg.device_name.trim().is_empty() {
        cfg.device_name = default_device_name();
    }
    persist_if_changed(&cfg, &original, &path)?;

    let api = BridgeApi::new(&cfg.api_base)?;
    if cfg.is_paired() && !force {
        println!(
            "This PC is already paired with ReconMint (device: {}).",
            cfg.device_name
        );
        println!("Run `ReconBridge pair --force` to replace the saved pairing.");
        return Ok(());
    }
    perform_pairing(&api, &mut cfg, &path, cli.no_open)
}

fn cmd_status(cli: Cli, path: PathBuf, cfg: Config) -> Result<()> {
    let api_base = effective_api_base(&cli, &cfg)?;
    let tally_url = effective_tally_url(&cli, &cfg)?;
    let tally = TallyClient::new(&tally_url)?;

    println!("Config path : {}", path.display());
    for line in reconmint_bridge::signing::self_check_lines() {
        println!("{line}");
    }
    println!("API base    : {}", api_base);
    println!("Device name : {}", cfg.device_name);
    if cfg.is_paired() {
        println!("Pairing     : paired (device token saved)");
    } else {
        println!("Pairing     : not paired (run `ReconBridge pair`)");
    }
    let install = detect_tally_install();
    println!("TallyPrime install : {}", describe_install(install.as_ref()));
    println!(
        "TallyPrime process : {}",
        if tally_process_running() {
            "running"
        } else {
            "not running"
        }
    );
    println!("Tally URL   : {}", tally.url());
    let status = tally.ping();
    if status.reachable {
        println!("TallyPrime  : reachable");
        if status.companies.is_empty() {
            println!("Companies   : none reported (open a company in TallyPrime)");
        } else {
            println!("Companies   : {}", status.companies.join(", "));
            if !status.active_company.is_empty() {
                println!("Active      : {}", status.active_company);
            }
        }
    } else {
        println!("TallyPrime  : unreachable");
        println!("Details     : {}", status.error);
        print_enable_port_steps(install.as_ref());
    }
    Ok(())
}

fn print_enable_port_steps(install: Option<&reconmint_bridge::tally_detect::TallyInstall>) {
    println!("How to enable TallyPrime's HTTP server on port 9000:");
    for (i, step) in enable_port_9000_steps(install).iter().enumerate() {
        println!("  {}. {}", i + 1, step);
    }
}

fn cmd_push(
    cli: Cli,
    _path: PathBuf,
    cfg: Config,
    zip: &Path,
    company: Option<&str>,
) -> Result<()> {
    let tally_url = effective_tally_url(&cli, &cfg)?;
    let tally = TallyClient::new(&tally_url)?;
    let bytes =
        std::fs::read(zip).with_context(|| format!("Failed to read zip file {}", zip.display()))?;
    let result = tally.push_zip_bytes(&bytes, company.unwrap_or(""));
    print_push_summary(&result);
    if !result.ok {
        if !result.error.is_empty() {
            bail!("{}", result.error);
        }
        bail!(
            "TallyPrime reported errors while importing {}.",
            zip.display()
        );
    }
    Ok(())
}

fn print_phase(label: &str, phase: &PhaseResult) {
    println!(
        "{label:<15}: ok={} created={} altered={} deleted={} errors={} exceptions={}",
        phase.ok, phase.created, phase.altered, phase.deleted, phase.errors, phase.exceptions
    );
}

fn print_push_summary(result: &PushResult) {
    print_phase("Masters", &result.masters);
    for (index, phase) in result.vouchers.iter().enumerate() {
        let part = phase.part.unwrap_or((index + 1) as u32);
        print_phase(&format!("Voucher part {part}"), phase);
    }
    println!(
        "Totals         : created={} altered={} errors={} exceptions={}",
        result.totals.created,
        result.totals.altered,
        result.totals.errors,
        result.totals.exceptions
    );
    if result.aborted_after_masters {
        println!("Vouchers were not pushed because the masters import failed.");
    }
    if !result.error.is_empty() {
        println!("Error          : {}", result.error);
    }
    for line_error in &result.line_errors {
        if line_error.message != result.error {
            println!("  - {}", line_error.message);
        }
    }
    println!(
        "Result         : {}",
        if result.ok { "OK" } else { "FAILED" }
    );
}

/// Log reachability transitions and publish the status to the tray panel.
fn note_tally_status(status: &TallyStatus, last_reachable: &mut Option<bool>) {
    match (status.reachable, *last_reachable) {
        (false, previous) if previous != Some(false) => {
            eprintln!("[{}] TallyPrime unreachable: {}", now_hms(), status.error);
        }
        (true, Some(false)) => {
            println!(
                "[{}] TallyPrime is reachable again ({} companies loaded).",
                now_hms(),
                status.companies.len()
            );
        }
        _ => {}
    }
    *last_reachable = Some(status.reachable);
    reconmint_bridge::tray::set_status(
        status.reachable,
        status.companies.clone(),
        status.active_company.clone(),
    );
}

fn send_heartbeat(api: &BridgeApi, tally_url: &str, cfg: &Config, status: &TallyStatus) {
    let payload = HeartbeatPayload {
        app_version: APP_VERSION.to_string(),
        tally_url: tally_url.to_string(),
        tally_reachable: status.reachable,
        // Company names + GSTINs sync so the convert page can offer them as
        // prefill dropdowns. Ledger/voucher data never leaves this PC.
        companies: status
            .company_details
            .iter()
            .map(|c| reconmint_bridge::api::CompanyDetail {
                name: c.name.clone(),
                gstin: c.gstin.clone(),
            })
            .collect(),
    };
    // Best effort: heartbeat failures are ignored so job polling continues.
    let _ = api.heartbeat(&cfg.device_token, &payload);
}

fn submit_with_retry(
    api: &BridgeApi,
    token: &str,
    job_id: &str,
    result: &PushResult,
) -> Result<()> {
    let mut delay = Duration::from_secs(2);
    let mut last_error: Option<anyhow::Error> = None;
    for attempt in 1..=3 {
        match api.submit_result(token, job_id, result) {
            Ok(()) => return Ok(()),
            Err(err) => {
                last_error = Some(err);
                if attempt < 3 {
                    eprintln!(
                        "  result submit attempt {attempt} failed; retrying in {}s...",
                        delay.as_secs()
                    );
                    sleep(delay);
                    delay = (delay * 2).min(Duration::from_secs(10));
                }
            }
        }
    }
    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("result submit failed")))
}

fn run_loop(api: &BridgeApi, tally: &TallyClient, cfg: &Config) -> Result<()> {
    let mut last_heartbeat: Option<Instant> = None;
    let mut last_ping: Option<Instant> = None;
    let mut last_status: Option<TallyStatus> = None;
    let mut last_tally_reachable: Option<bool> = None;
    let mut network_backoff = Backoff::new(Duration::from_secs(2), Duration::from_secs(60));
    let mut rate_backoff = Backoff::new(Duration::from_secs(5), Duration::from_secs(120));
    let mut auth_backoff = Backoff::new(Duration::from_secs(30), Duration::from_secs(300));
    // Unsealed once for the session; never persists beyond this process.
    let device_private_key = cfg.device_private_key();

    loop {
        // Local Tally ping every 3s keeps the panel/dot/tooltip fresh;
        // the server heartbeat stays at 60s (no extra API traffic).
        if last_ping.is_none_or(|at| at.elapsed() >= Duration::from_secs(3)) {
            let status = tally.ping();
            note_tally_status(&status, &mut last_tally_reachable);
            last_status = Some(status);
            last_ping = Some(Instant::now());
        }
        if last_heartbeat.is_none_or(|at| at.elapsed() >= HEARTBEAT_INTERVAL) {
            if let Some(status) = &last_status {
                send_heartbeat(api, tally.url(), cfg, status);
            }
            last_heartbeat = Some(Instant::now());
        }

        match api.claim_job(&cfg.device_token) {
            Ok(Some(job)) => {
                network_backoff.reset();
                rate_backoff.reset();
                auth_backoff.reset();
                let label = if job.filename.trim().is_empty() {
                    job.job_id.clone()
                } else {
                    format!("{} ({})", job.job_id, job.filename)
                };
                println!("[{}] Claimed job {}", now_hms(), label);
                let result =
                    process_job_package(tally, &job, device_private_key.as_ref());
                println!(
                    "[{}] Job {}: {} (created={} altered={} errors={} exceptions={})",
                    now_hms(),
                    job.job_id,
                    if result.ok { "OK" } else { "FAILED" },
                    result.totals.created,
                    result.totals.altered,
                    result.totals.errors,
                    result.totals.exceptions
                );
                for line_error in &result.line_errors {
                    if line_error.message != result.error {
                        println!("    {}", line_error.message);
                    }
                }
                if !result.error.is_empty() {
                    println!("    {}", result.error);
                }
                if let Err(err) = submit_with_retry(api, &cfg.device_token, &job.job_id, &result) {
                    eprintln!(
                        "[{}] Could not report result for job {}: {err:#}",
                        now_hms(),
                        job.job_id
                    );
                }
            }
            Ok(None) => {
                network_backoff.reset();
                rate_backoff.reset();
                auth_backoff.reset();
                sleep(EMPTY_CLAIM_SLEEP);
            }
            Err(err) => match err.status {
                Some(401) | Some(403) => {
                    let delay = auth_backoff.next();
                    eprintln!(
                        "[{}] ReconMint rejected the device token (HTTP 401). Re-pair with \
                         `ReconBridge pair --force`. Retrying in {}s.",
                        now_hms(),
                        delay.as_secs()
                    );
                    sleep(delay);
                }
                Some(429) => {
                    let delay = rate_backoff.next();
                    eprintln!(
                        "[{}] ReconMint rate-limited job claims (HTTP 429). Retrying in {}s.",
                        now_hms(),
                        delay.as_secs()
                    );
                    sleep(delay);
                }
                _ => {
                    let delay = network_backoff.next();
                    eprintln!(
                        "[{}] Job claim failed: {err}. Retrying in {}s.",
                        now_hms(),
                        delay.as_secs()
                    );
                    sleep(delay);
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn base_cli() -> Cli {
        Cli {
            command: None,
            api_base: None,
            tally_url: None,
            config: None,
            no_open: false,
            show_console: false,
        }
    }

    #[test]
    fn backoff_doubles_and_resets() {
        let mut backoff = Backoff::new(Duration::from_secs(2), Duration::from_secs(5));
        assert_eq!(backoff.next(), Duration::from_secs(2));
        assert_eq!(backoff.next(), Duration::from_secs(4));
        assert_eq!(backoff.next(), Duration::from_secs(5));
        assert_eq!(backoff.next(), Duration::from_secs(5));
        backoff.reset();
        assert_eq!(backoff.next(), Duration::from_secs(2));
    }

    #[test]
    fn api_base_precedence_cli_over_config() {
        let cfg = Config {
            api_base: "https://config.example".to_string(),
            ..Config::default()
        };
        let mut cli = base_cli();
        assert_eq!(
            effective_api_base(&cli, &cfg).unwrap(),
            "https://config.example"
        );
        cli.api_base = Some("http://127.0.0.1:8000/".to_string());
        assert_eq!(
            effective_api_base(&cli, &cfg).unwrap(),
            "http://127.0.0.1:8000"
        );
    }

    #[test]
    fn tally_url_precedence_and_loopback_validation() {
        let mut cfg = Config::default();
        let cli = base_cli();
        assert_eq!(
            effective_tally_url(&cli, &cfg).unwrap(),
            "http://127.0.0.1:9000"
        );
        cfg.tally_url = "http://localhost:9100".to_string();
        assert_eq!(
            effective_tally_url(&cli, &cfg).unwrap(),
            "http://localhost:9100"
        );
        let mut cli = base_cli();
        cli.tally_url = Some("http://example.com:9000".to_string());
        assert!(effective_tally_url(&cli, &cfg).is_err());
        cli.tally_url = Some("http://127.0.0.1:9200".to_string());
        assert_eq!(
            effective_tally_url(&cli, &cfg).unwrap(),
            "http://127.0.0.1:9200"
        );
    }

    #[test]
    fn persist_if_changed_only_writes_on_change() {
        let dir =
            std::env::temp_dir().join(format!("reconmint-bridge-persist-{}", std::process::id()));
        let path = PathBuf::from(&dir).join("config.json");
        let original = Config::default();
        persist_if_changed(&original, &original, &path).unwrap();
        assert!(!path.exists());
        let mut changed = original.clone();
        changed.tally_url = "http://localhost:9999".to_string();
        persist_if_changed(&changed, &original, &path).unwrap();
        assert!(path.exists());
        assert_eq!(Config::load(&path).unwrap(), changed);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
