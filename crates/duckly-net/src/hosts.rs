//! DNS check for connections other libraries make (decision 042).

use std::time::Duration;

use async_trait::async_trait;
use duckly_ports::HostCheck;

use crate::is_blocked_ip;

/// Resolves with the system resolver and allows a host only when every address is public.
/// Names that do not resolve in time are refused.
#[derive(Debug, Clone, Copy)]
pub struct DnsHostCheck {
    /// How long one lookup may take.
    pub timeout: Duration,
}

impl Default for DnsHostCheck {
    /// 3 s per lookup.
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(3),
        }
    }
}

#[async_trait]
impl HostCheck for DnsHostCheck {
    async fn is_public(&self, host: &str) -> bool {
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let lookup = tokio::net::lookup_host((host, 0));
        match tokio::time::timeout(self.timeout, lookup).await {
            Ok(Ok(found)) => {
                let mut any = false;
                for addr in found {
                    if is_blocked_ip(addr.ip()) {
                        return false;
                    }
                    any = true;
                }
                any
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Literal addresses and `localhost` resolve without the network.
    #[tokio::test]
    async fn only_hosts_with_public_addresses_pass() {
        let check = DnsHostCheck::default();
        assert!(check.is_public("93.184.216.34").await);
        assert!(check.is_public("[2606:4700::1111]").await);
        assert!(!check.is_public("127.0.0.1").await);
        assert!(!check.is_public("192.168.1.1").await);
        assert!(!check.is_public("[::1]").await);
        assert!(!check.is_public("localhost").await);
    }
}
