//! Shared `NetworkPolicy` enforcement (syntax + DNS resolution).

use crate::common::runtime::Runtime;
use crate::session::{CaptureError, NetworkPolicy};
use std::net::SocketAddr;

/// Checks `url` against `policy`, resolving DNS if `url` uses a hostname.
pub(crate) fn check_network_url(policy: NetworkPolicy, url: &str) -> Result<(), CaptureError> {
    match policy {
        NetworkPolicy::Unrestricted => Ok(()),
        NetworkPolicy::PublicOnly => public_addresses(url).map(|_| ()),
    }
}

/// The addresses of the host in `url`, all of them public.
pub(crate) fn public_addresses(url: &str) -> Result<Vec<SocketAddr>, CaptureError> {
    let (host, port) = NetworkPolicy::public_host(url)?;
    let addresses = Runtime::lookup(&host, port)?;
    if addresses.is_empty() {
        return Err(CaptureError::target(format!(
            "capture host `{host}` resolved to no addresses"
        )));
    }
    if let Some(private) = addresses
        .iter()
        .find(|address| !NetworkPolicy::is_public_ip(address.ip()))
    {
        return Err(CaptureError::target(format!(
            "capture host `{host}` resolved to non-public address `{}`",
            private.ip()
        )));
    }
    Ok(addresses)
}
