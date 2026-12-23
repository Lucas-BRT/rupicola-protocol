use super::CaptureError;
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

const DEFAULT_HTTP_PORT: u16 = 80;
const DEFAULT_HTTPS_PORT: u16 = 443;
const CGNAT_FIRST_OCTET: u8 = 100;
const CGNAT_MIN_SECOND_OCTET: u8 = 64;
const CGNAT_MAX_SECOND_OCTET: u8 = 127;

/// Network access policy enforced by web capture backends (`CdpBackend`, `FirefoxBackend`).
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum NetworkPolicy {
    /// Any URL is permitted (suitable for trusted local dev targets).
    #[default]
    Unrestricted,
    /// The browser reaches only public IP addresses: not loopback, private networks, link-local
    /// and cloud metadata addresses, or the other IANA special-purpose ranges.
    ///
    /// It holds for everything the browser does: redirects, frames, popups, workers and
    /// `WebSocket`s as well as the target, which must also be an `http://` or `https://` URL
    /// without credentials. The browser is given a proxy inside this process, which connects
    /// only to addresses it has checked, so a DNS name whose answers change is no way around.
    /// `WebRTC` gets no direct connections. The proxy connects by itself: a proxy configured on
    /// the machine is not used.
    PublicOnly,
}

impl NetworkPolicy {
    /// Returns a policy that permits only public HTTP(S) destinations.
    #[must_use]
    pub const fn public_only() -> Self {
        Self::PublicOnly
    }

    /// Whether `ip` is a globally routable public IP address.
    #[must_use]
    pub fn is_public_ip(ip: IpAddr) -> bool {
        match ip {
            IpAddr::V4(v4) => is_public_v4(v4),
            IpAddr::V6(v6) => is_public_v6(v6),
        }
    }

    /// Validates URL syntax and literal IP addresses under `self`.
    ///
    /// Returns `Ok(Some((host, port)))` when DNS resolution is still needed for a hostname,
    /// or `Ok(None)` when no resolution is required.
    ///
    /// # Errors
    ///
    /// Returns an [`super::ErrorClass::Target`] error if the URL violates `self`.
    pub fn check_url_syntax(self, raw: &str) -> Result<Option<(String, u16)>, CaptureError> {
        if self == Self::Unrestricted {
            return Ok(None);
        }
        let (host, port) = Self::public_host(raw)?;
        Ok(host.parse::<IpAddr>().is_err().then_some((host, port)))
    }

    /// The host and port of `raw`, unless the URL alone shows that it is not public.
    pub(crate) fn public_host(raw: &str) -> Result<(String, u16), CaptureError> {
        let url = raw.trim();
        if url.is_empty() || url.chars().any(char::is_control) || url.contains(char::is_whitespace)
        {
            return Err(CaptureError::target(
                "capture URL must be a valid HTTP(S) URL",
            ));
        }
        let (rest, default_port) = if let Some(rest) = url.strip_prefix("http://") {
            (rest, DEFAULT_HTTP_PORT)
        } else if let Some(rest) = url.strip_prefix("https://") {
            (rest, DEFAULT_HTTPS_PORT)
        } else {
            return Err(CaptureError::target(
                "capture URL must use http:// or https://",
            ));
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let (host, port) = split_authority(authority, default_port)?;
        let lower = host.trim_end_matches('.').to_ascii_lowercase();
        if lower == "localhost" || lower.ends_with(".localhost") {
            return Err(CaptureError::target(
                "capture target host `localhost` is blocked by NetworkPolicy::PublicOnly",
            ));
        }
        if let Ok(ip) = host.parse::<IpAddr>()
            && !Self::is_public_ip(ip)
        {
            return Err(CaptureError::target(format!(
                "capture target IP `{ip}` is blocked by NetworkPolicy::PublicOnly"
            )));
        }
        Ok((host, port))
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    let is_this_network = octets[0] == 0;
    let is_cgnat = octets[0] == CGNAT_FIRST_OCTET
        && (CGNAT_MIN_SECOND_OCTET..=CGNAT_MAX_SECOND_OCTET).contains(&octets[1]);
    let is_ietf_protocol = octets[0] == 192 && octets[1] == 0 && octets[2] == 0;
    let is_benchmarking = octets[0] == 198 && (18..=19).contains(&octets[1]);
    let is_reserved = octets[0] >= 240;
    !(is_this_network
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || is_cgnat
        || is_ietf_protocol
        || is_benchmarking
        || is_reserved)
}

fn ipv4_from_segments(hi: u16, lo: u16) -> Ipv4Addr {
    Ipv4Addr::from((u32::from(hi) << 16) | u32::from(lo))
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let seg = ip.segments();
    let is_nat64_well_known = seg[0] == 0x0064
        && seg[1] == 0xff9b
        && seg[2] == 0
        && seg[3] == 0
        && seg[4] == 0
        && seg[5] == 0;
    let is_nat64_local = seg[0] == 0x0064 && seg[1] == 0xff9b && seg[2] == 0x0001;
    let is_discard = seg[0] == 0x0100 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0;
    let is_documentation = seg[0] == 0x2001 && seg[1] == 0x0db8;
    let is_6to4 = seg[0] == 0x2002;
    let is_site_local = (seg[0] & 0xffc0) == 0xfec0;

    !(ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_unique_local()
        || ip.is_unicast_link_local()
        || is_nat64_local
        || is_discard
        || is_documentation
        || is_site_local
        || ip.to_ipv4_mapped().is_some_and(|v4| !is_public_v4(v4))
        || (is_nat64_well_known && !is_public_v4(ipv4_from_segments(seg[6], seg[7])))
        || (is_6to4 && !is_public_v4(ipv4_from_segments(seg[1], seg[2]))))
}

fn parse_port(port: &str) -> Result<u16, CaptureError> {
    let parsed = port
        .parse::<u16>()
        .map_err(|_| CaptureError::target("invalid port in capture URL"))?;
    if parsed == 0 {
        return Err(CaptureError::target("port 0 is not valid in capture URL"));
    }
    Ok(parsed)
}

fn split_authority(authority: &str, default_port: u16) -> Result<(String, u16), CaptureError> {
    if authority.is_empty() {
        return Err(CaptureError::target("capture URL must include a host"));
    }
    if authority.contains('@') {
        return Err(CaptureError::target(
            "capture URL must not contain userinfo",
        ));
    }
    if authority.contains('\\') {
        return Err(CaptureError::target("capture URL host is invalid"));
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let Some(end) = rest.find(']') else {
            return Err(CaptureError::target("invalid IPv6 host in capture URL"));
        };
        let host = &rest[..end];
        if host.parse::<Ipv6Addr>().is_err() {
            return Err(CaptureError::target("invalid IPv6 address in capture URL"));
        }
        let after = &rest[end + 1..];
        let port = if after.is_empty() {
            default_port
        } else if let Some(port_str) = after.strip_prefix(':') {
            parse_port(port_str)?
        } else {
            return Err(CaptureError::target("invalid port in capture URL"));
        };
        return Ok((host.to_owned(), port));
    }
    if authority.contains('[') || authority.contains(']') {
        return Err(CaptureError::target("invalid host brackets in capture URL"));
    }
    if let Some((host, port_str)) = authority.split_once(':') {
        if host.is_empty() || port_str.contains(':') {
            return Err(CaptureError::target("invalid host or port in capture URL"));
        }
        return Ok((host.to_owned(), parse_port(port_str)?));
    }
    Ok((authority.to_owned(), default_port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_ip_table_rejects_iana_special_purpose_and_embedded_private_ranges() {
        let cases: &[(&str, bool)] = &[
            ("93.184.216.34", true),
            ("1.1.1.1", true),
            ("0.0.0.0", false),
            ("0.10.0.1", false),
            ("10.0.0.1", false),
            ("100.64.0.1", false),
            ("127.0.0.1", false),
            ("169.254.169.254", false),
            ("172.16.0.1", false),
            ("192.0.0.1", false),
            ("192.0.2.1", false),
            ("192.168.1.1", false),
            ("198.18.0.1", false),
            ("198.19.255.254", false),
            ("198.51.100.1", false),
            ("203.0.113.1", false),
            ("224.0.0.1", false),
            ("240.0.0.1", false),
            ("255.255.255.255", false),
            ("2606:2800:220:1:248:1893:25c8:1946", true),
            ("::", false),
            ("::1", false),
            ("::ffff:127.0.0.1", false),
            ("::ffff:93.184.216.34", true),
            ("64:ff9b::10.0.0.1", false),
            ("64:ff9b::93.184.216.34", true),
            ("64:ff9b:1::1", false),
            ("100::1", false),
            ("2001:db8::1", false),
            ("2002:7f00:0001::1", false), // 6to4 -> 127.0.0.1
            ("2002:0a00:0001::1", false), // 6to4 -> 10.0.0.1
            ("2002:5db8:d822::1", true),  // 6to4 -> 93.184.216.34
            ("fc00::1", false),
            ("fe80::1", false),
            ("fec0::1", false),
            ("ff02::1", false),
        ];

        for &(raw, expected_public) in cases {
            let ip: IpAddr = raw.parse().unwrap();
            assert_eq!(
                NetworkPolicy::is_public_ip(ip),
                expected_public,
                "unexpected is_public_ip({raw})"
            );
        }
    }
}
