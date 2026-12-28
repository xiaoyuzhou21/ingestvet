#![forbid(unsafe_code)]
//! ingestvet: deterministic pack + receipt for files about to be fed
//! to an AI agent. See README.md for the contract.

pub mod bundle;
pub mod core;
pub mod demo;
pub mod i18n;
pub mod json;
pub mod jsonfmt;
pub mod mcp;
pub mod pdffmt;
pub mod sha256;
pub mod sniff;
pub mod sqlitefmt;
pub mod tabular;
pub mod textenc;
pub mod txtfmt;
pub mod util;
pub mod xlsx;
