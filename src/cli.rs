use clap::{Parser, Subcommand};
use std::path::PathBuf;

/// Command line interface for `reconmint-bridge`.
#[derive(Debug, Clone, Parser)]
#[command(
    name = "reconmint-bridge",
    version,
    about = "ReconBridge - pushes ReconMint TallyPrime import packages to this PC's local TallyPrime."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,

    /// ReconMint API base URL (env: RECONMINT_API_BASE)
    #[arg(long, global = true, env = "RECONMINT_API_BASE", value_name = "URL")]
    pub api_base: Option<String>,

    /// Local TallyPrime HTTP server URL (env: RECONMINT_TALLY_URL)
    #[arg(long, global = true, env = "RECONMINT_TALLY_URL", value_name = "URL")]
    pub tally_url: Option<String>,

    /// Config file path (env: RECONMINT_BRIDGE_CONFIG)
    #[arg(
        long,
        global = true,
        env = "RECONMINT_BRIDGE_CONFIG",
        value_name = "PATH"
    )]
    pub config: Option<PathBuf>,

    /// Do not open the pairing URL in the default browser
    #[arg(long, global = true)]
    pub no_open: bool,

    /// Keep the console window visible instead of minimizing to the system tray (run mode)
    #[arg(long, global = true)]
    pub show_console: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum Commands {
    /// Pair this PC (if needed) and poll ReconMint for Tally pushes (default)
    Run,
    /// Pair or re-pair this PC with ReconMint
    Pair {
        /// Replace an existing saved pairing
        #[arg(long)]
        force: bool,
    },
    /// Show config path, pairing state and local TallyPrime status
    Status,
    /// Push a ReconMint export zip to local TallyPrime without the cloud
    Push {
        /// Path to the ReconMint export zip (Masters_Ledgers.xml + Vouchers_Import*.xml)
        #[arg(long, value_name = "PATH")]
        zip: PathBuf,
        /// Override the company name inside every XML envelope
        #[arg(long, value_name = "NAME")]
        company: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_subcommand_defaults_to_run() {
        let cli = Cli::try_parse_from(["reconmint-bridge"]).unwrap();
        assert!(cli.command.is_none());
        assert!(!cli.no_open);
    }

    #[test]
    fn parses_run_with_global_flags() {
        let cli = Cli::try_parse_from([
            "reconmint-bridge",
            "run",
            "--api-base",
            "http://127.0.0.1:8000",
            "--tally-url",
            "http://localhost:9100",
            "--config",
            r"C:\temp\bridge.json",
            "--no-open",
        ])
        .unwrap();
        assert_eq!(cli.command, Some(Commands::Run));
        assert_eq!(cli.api_base.as_deref(), Some("http://127.0.0.1:8000"));
        assert_eq!(cli.tally_url.as_deref(), Some("http://localhost:9100"));
        assert_eq!(cli.config, Some(PathBuf::from(r"C:\temp\bridge.json")));
        assert!(cli.no_open);
    }

    #[test]
    fn parses_pair_and_force() {
        let cli = Cli::try_parse_from(["reconmint-bridge", "pair", "--force"]).unwrap();
        assert_eq!(cli.command, Some(Commands::Pair { force: true }));
        let cli = Cli::try_parse_from(["reconmint-bridge", "pair"]).unwrap();
        assert_eq!(cli.command, Some(Commands::Pair { force: false }));
    }

    #[test]
    fn global_flags_may_precede_subcommand() {
        let cli = Cli::try_parse_from([
            "reconmint-bridge",
            "--api-base",
            "http://127.0.0.1:8000",
            "pair",
            "--force",
        ])
        .unwrap();
        assert_eq!(cli.api_base.as_deref(), Some("http://127.0.0.1:8000"));
        assert_eq!(cli.command, Some(Commands::Pair { force: true }));
    }

    #[test]
    fn parses_status() {
        let cli = Cli::try_parse_from([
            "reconmint-bridge",
            "status",
            "--tally-url",
            "http://localhost:9000",
        ])
        .unwrap();
        assert_eq!(cli.command, Some(Commands::Status));
        assert_eq!(cli.tally_url.as_deref(), Some("http://localhost:9000"));
    }

    #[test]
    fn parses_push_with_optional_company() {
        let cli = Cli::try_parse_from([
            "reconmint-bridge",
            "push",
            "--zip",
            "package.zip",
            "--company",
            "Acme Co",
            "--tally-url",
            "http://localhost:9000",
        ])
        .unwrap();
        assert_eq!(
            cli.command,
            Some(Commands::Push {
                zip: PathBuf::from("package.zip"),
                company: Some("Acme Co".to_string()),
            })
        );
        let cli =
            Cli::try_parse_from(["reconmint-bridge", "push", "--zip", "package.zip"]).unwrap();
        assert_eq!(
            cli.command,
            Some(Commands::Push {
                zip: PathBuf::from("package.zip"),
                company: None,
            })
        );
    }

    #[test]
    fn push_requires_zip() {
        assert!(Cli::try_parse_from(["reconmint-bridge", "push", "--company", "Acme"]).is_err());
    }

    #[test]
    fn rejects_unknown_arguments() {
        assert!(Cli::try_parse_from(["reconmint-bridge", "run", "--bogus"]).is_err());
    }
}
