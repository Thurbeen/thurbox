mod client;
mod service;
mod uses;
mod wire;

#[cfg(target_os = "linux")]
mod caller;
#[cfg(target_os = "linux")]
mod held;
#[cfg(target_os = "linux")]
mod keyring;
#[cfg(target_os = "linux")]
mod peer;
#[cfg(target_os = "linux")]
mod proxy;
#[cfg(target_os = "linux")]
mod redact;
#[cfg(target_os = "linux")]
mod serve;
#[cfg(target_os = "linux")]
mod socket;
#[cfg(target_os = "linux")]
mod source;

pub use client::{BrokerError, Client, Opened, SaveItem};
pub use service::{BrokerConfig, ServiceConfig};
pub use uses::{Use, UseLog, UseOutcome};
pub use wire::{SourceReport, SourceState};

#[cfg(target_os = "linux")]
pub use serve::serve;

pub const KEYRING: &str = "keyring";
pub const SHORTEST_VALUE: usize = 8;
