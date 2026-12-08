//! Pure URL checks: scheme allowlist, literal IPs and local host names.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use duckly_model::{PolicyViolation, Url};
use duckly_ports::{Purpose, Trust, UrlVetter, VetContext};

/// `true` when `ip` is inside `base/prefix`.
fn in_v4(ip: Ipv4Addr, base: [u8; 4], prefix: u32) -> bool {
    let mask = u32::MAX.checked_shl(32 - prefix).unwrap_or(0);
    u32::from(ip) & mask == u32::from(Ipv4Addr::from(base)) & mask
}

fn in_v6(ip: Ipv6Addr, base: Ipv6Addr, prefix: u32) -> bool {
    let mask = u128::MAX.checked_shl(128 - prefix).unwrap_or(0);
    u128::from(ip) & mask == u128::from(base) & mask
}

/// Ranges a remote addon must never make us connect to.
const BLOCKED_V4: [([u8; 4], u32); 11] = [
    ([0, 0, 0, 0], 8),      // "this network"
    ([10, 0, 0, 0], 8),     // private
    ([100, 64, 0, 0], 10),  // carrier-grade NAT
    ([127, 0, 0, 0], 8),    // loopback
    ([169, 254, 0, 0], 16), // link-local (cloud metadata lives here)
    ([172, 16, 0, 0], 12),  // private
    ([192, 0, 0, 0], 24),   // IETF protocol assignments
    ([192, 168, 0, 0], 16), // private
    ([198, 18, 0, 0], 15),  // benchmarking
    ([224, 0, 0, 0], 4),    // multicast
    ([240, 0, 0, 0], 4),    // reserved and broadcast
];

/// Loopback, private, link-local, unique-local, multicast and reserved addresses.
pub fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => BLOCKED_V4
            .iter()
            .any(|(base, prefix)| in_v4(v4, *base, *prefix)),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_blocked_ip(IpAddr::V4(v4));
            }
            v6.is_unspecified()
                || v6.is_loopback()
                || v6.is_multicast()
                || in_v6(v6, Ipv6Addr::new(0xfc00, 0, 0, 0, 0, 0, 0, 0), 7) // unique local
                || in_v6(v6, Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0), 10) // link local
        }
    }
}

fn is_local_name(name: &str) -> bool {
    let name = name.trim_end_matches('.').to_ascii_lowercase();
    name == "localhost"
        || name.ends_with(".localhost")
        || name.ends_with(".local")
        || name.ends_with(".internal")
}

/// The default rules from the security section of the spec.
#[derive(Debug, Clone, Copy, Default)]
pub struct DefaultUrlVetter;

impl UrlVetter for DefaultUrlVetter {
    fn vet(&self, url: &Url, ctx: VetContext) -> Result<(), PolicyViolation> {
        let local = ctx.trust == Trust::Local;
        let scheme = url.scheme();
        let allowed = match ctx.purpose {
            Purpose::Addon => scheme == "https" || (local && scheme == "http"),
            Purpose::Stream => {
                matches!(scheme, "http" | "https" | "rtmp") || (local && scheme == "file")
            }
            Purpose::Media => matches!(scheme, "http" | "https") || (local && scheme == "file"),
            // HTTP announces go through the BitTorrent library's own client, which follows
            // redirects we cannot check, so remote addons get UDP trackers only (042).
            Purpose::Tracker => scheme == "udp" || (local && matches!(scheme, "http" | "https")),
        };
        if !allowed {
            return Err(PolicyViolation::SchemeNotAllowed);
        }
        if local {
            return Ok(());
        }
        // IPv6 hosts come in brackets: `[::1]`.
        let private = match url.host_str() {
            None => true,
            Some(host) => match host.trim_start_matches('[').trim_end_matches(']').parse() {
                Ok(ip) => is_blocked_ip(ip),
                Err(_) => is_local_name(host),
            },
        };
        if private {
            Err(PolicyViolation::PrivateAddress)
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vet(url: &str, trust: Trust, purpose: Purpose) -> Result<(), PolicyViolation> {
        let url = Url::parse(url).map_err(|_| PolicyViolation::SchemeNotAllowed)?;
        DefaultUrlVetter.vet(&url, VetContext { trust, purpose })
    }

    #[test]
    fn remote_addons_need_https_and_public_hosts() {
        use PolicyViolation::{PrivateAddress, SchemeNotAllowed};
        let r = |u| vet(u, Trust::Remote, Purpose::Addon);
        assert_eq!(r("https://addon.example.com/manifest.json"), Ok(()));
        assert_eq!(
            r("http://addon.example.com/manifest.json"),
            Err(SchemeNotAllowed)
        );
        assert_eq!(r("https://127.0.0.1/manifest.json"), Err(PrivateAddress));
        assert_eq!(r("https://10.1.2.3/"), Err(PrivateAddress));
        assert_eq!(r("https://169.254.169.254/latest"), Err(PrivateAddress));
        assert_eq!(r("https://[::1]/"), Err(PrivateAddress));
        assert_eq!(r("https://[::ffff:192.168.0.1]/"), Err(PrivateAddress));
        assert_eq!(r("https://[fd00::1]/"), Err(PrivateAddress));
        assert_eq!(r("https://localhost/"), Err(PrivateAddress));
        assert_eq!(r("https://printer.local/"), Err(PrivateAddress));
        assert_eq!(r("https://8.8.8.8/"), Ok(()));
        assert_eq!(r("file:///etc/passwd"), Err(SchemeNotAllowed));
    }

    #[test]
    fn local_addons_may_use_http_and_lan() {
        assert_eq!(
            vet(
                "http://192.168.1.5:7000/manifest.json",
                Trust::Local,
                Purpose::Addon
            ),
            Ok(())
        );
        assert_eq!(
            vet("file:///movies/a.mkv", Trust::Local, Purpose::Stream),
            Ok(())
        );
        assert_eq!(
            vet("ftp://192.168.1.5/", Trust::Local, Purpose::Addon),
            Err(PolicyViolation::SchemeNotAllowed)
        );
    }

    #[test]
    fn streams_allow_rtmp_but_media_does_not() {
        assert_eq!(
            vet("rtmp://live.example.com/x", Trust::Remote, Purpose::Stream),
            Ok(())
        );
        assert_eq!(
            vet("rtmp://live.example.com/x", Trust::Remote, Purpose::Media),
            Err(PolicyViolation::SchemeNotAllowed)
        );
    }

    #[test]
    fn blocked_ranges() {
        let blocked = [
            "0.1.2.3",
            "100.64.0.1",
            "172.31.255.255",
            "224.0.0.1",
            "255.255.255.255",
        ];
        for ip in blocked {
            assert!(ip.parse().is_ok_and(is_blocked_ip), "{ip}");
        }
        let open = [
            "1.1.1.1",
            "172.32.0.1",
            "100.128.0.1",
            "2001:4860:4860::8888",
        ];
        for ip in open {
            assert!(ip.parse().is_ok_and(|ip| !is_blocked_ip(ip)), "{ip}");
        }
    }

    #[test]
    fn remote_trackers_are_udp_on_public_hosts_only() {
        use PolicyViolation::{PrivateAddress, SchemeNotAllowed};
        let t = |u| vet(u, Trust::Remote, Purpose::Tracker);
        assert_eq!(t("udp://tracker.example.com:1337/announce"), Ok(()));
        assert_eq!(
            t("https://tracker.example.com/announce"),
            Err(SchemeNotAllowed)
        );
        assert_eq!(
            t("http://tracker.example.com:6969/announce"),
            Err(SchemeNotAllowed)
        );
        assert_eq!(t("udp://127.0.0.1:1337/announce"), Err(PrivateAddress));
        assert_eq!(t("udp://192.168.1.1:6969/announce"), Err(PrivateAddress));
        assert_eq!(t("udp://localhost:80"), Err(PrivateAddress));
        assert_eq!(t("wss://tracker.example.com"), Err(SchemeNotAllowed));

        let local = |u| vet(u, Trust::Local, Purpose::Tracker);
        assert_eq!(local("http://192.168.1.1:6969/announce"), Ok(()));
        assert_eq!(local("https://tracker.lan/announce"), Ok(()));
        assert_eq!(local("wss://tracker.lan"), Err(SchemeNotAllowed));
    }
}
