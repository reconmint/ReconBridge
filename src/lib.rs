//! ReconMint Bridge: local TallyPrime connector for ReconMint.
//!
//! The bridge runs on the CA's Windows PC, pairs with the hosted ReconMint
//! backend via a device-code flow, polls a cloud-brokered job queue and pushes
//! ReconMint TallyPrime XML import packages to the local TallyPrime HTTP server
//! (`http://127.0.0.1:9000` by default).

pub mod api;
pub mod cli;
pub mod config;
pub mod crypto;
pub mod job;
pub mod package;
pub mod pairing;
pub mod result;
pub mod signing;
pub mod tally;
pub mod tally_detect;
pub mod tray;
