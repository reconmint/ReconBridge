# ReconBridge

ReconBridge is a small Windows helper that connects the hosted
[ReconMint](https://reconmint.in) web app to a **local TallyPrime** installation
on the same PC. When a user clicks **Push to Tally** in ReconMint, ReconBridge
claims the queued job over outbound HTTPS, imports `Masters_Ledgers.xml` and
`Vouchers_Import*.xml` into TallyPrime's local HTTP server
(`http://127.0.0.1:9000`), and reports the per-phase result back to ReconMint.

- No inbound ports are opened; all connections are outbound from the PC.
- TallyPrime stays on loopback only: ReconBridge accepts loopback Tally URLs
  (`127.0.0.1`, `localhost`, `::1`) and rejects remote hosts and credentials.
- The pairing token is stored in `%APPDATA%\ReconMint\Bridge\config.json` and
  is never printed or logged.

## Requirements

- Windows 10/11.
- TallyPrime with a company open and its HTTP server enabled:
  in TallyPrime press **F1 → Settings → Connectivity → Client/Server
  configuration**, set **Client/Server** to **Server** (or **Both**) and
  **Port** to **9000**.
- Internet access for outbound HTTPS to ReconMint.

## Install

Download `ReconBridge-<version>.exe` from the
[Releases](../../releases) page (or from reconmint.in/connect after pairing),
then run it. It is a self-contained executable (static MSVC CRT); no installer
or admin rights are required. Keep the console window open while pushing, or
add it to your Windows startup folder / Task Scheduler.

Code signing: releases are signed for free by [SignPath.io](https://about.signpath.io)
with a certificate issued by [SignPath Foundation](https://signpath.org)
(application submitted; signed releases will be published here once approved).
Until signed builds are available, Windows SmartScreen may show a prompt on
first run — click *More info* → *Run anyway*. Please verify the SHA-256 of
your download against the release notes before running it.

Uninstall: stop ReconBridge, delete the `.exe`, and (if you added autostart)
remove its entry/shortcut. Optionally delete
`%APPDATA%\ReconMint\Bridge\config.json` to remove the saved pairing.

## Usage

```
ReconBridge [--api-base URL] [--tally-url URL] [--config PATH] [--no-open] [COMMAND]

Commands:
  run      Pair if needed, then poll ReconMint and push jobs (default)
  pair     Pair / re-pair this PC with ReconMint   [--force] [--no-open]
  status   Show config path, pairing state and local TallyPrime status/companies
  push     Push a ReconMint export zip to local TallyPrime without the cloud
             --zip <PATH> [--company <NAME>]
```

Defaults: `--api-base https://reconmint.in`,
`--tally-url http://127.0.0.1:9000`.
Env vars: `RECONMINT_API_BASE`, `RECONMINT_TALLY_URL`,
`RECONMINT_BRIDGE_CONFIG`.

Pairing: on first run ReconBridge prints a short code and opens
`https://reconmint.in/connect?code=XXXX-XXXX`. Sign in to ReconMint and approve
the device; ReconBridge then polls, saves a device token, heartbeats Tally
reachability/companies every ~60 s, and claims jobs every ~2 s.

## Build from source

Requires a stable Rust toolchain (1.80+).

```powershell
cargo test
cargo build --release   # produces target\release\ReconBridge.exe (static CRT via .cargo/config.toml)
```

## Privacy

ReconBridge connects only to the ReconMint API base URL you configure
(default `https://reconmint.in`) to pair, heartbeat, claim jobs and report
results (created/altered/error counts and TallyPrime line-error messages).
Converted export packages are decoded **in memory**, pushed to your local
TallyPrime, and are not stored by ReconBridge. It makes no other network
connections.

## Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io),
certificate by [SignPath Foundation](https://signpath.org).

- Committers and reviewers:
  [ReconMint owners](https://github.com/orgs/reconmint/people?query=role%3Aowner)
- Approvers (code-signing release approval): repository owners (same link).
- Privacy policy: see [Privacy](#privacy) above. This program will not
  transfer any information to other networked systems unless specifically
  requested by the user or the person installing or operating it — the only
  networked system it contacts is the ReconMint API the user pairs it with,
  as described above.

## License

Apache-2.0. See [LICENSE](LICENSE).
