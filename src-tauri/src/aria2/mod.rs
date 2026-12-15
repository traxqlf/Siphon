pub mod client;
pub mod daemon;

#[cfg(test)]
mod rpc_test;

pub use client::{Aria2Rpc, Aria2Status};
pub use daemon::{locate_binary, Aria2Daemon, DownloadEngineConfig};
