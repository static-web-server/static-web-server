// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

//! Trusted proxy addresses and CIDR networks.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::str::FromStr;

/// An exact proxy IP address or a CIDR network.
///
/// CIDR networks must have zero host bits. IPv4-mapped IPv6 addresses
/// and networks are canonicalized to IPv4. IPv4 and IPv6 networks
/// otherwise match only addresses of their own family
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrustedProxy {
    network: IpAddr,
    prefix: u8,
}

impl From<IpAddr> for TrustedProxy {
    fn from(ip: IpAddr) -> Self {
        let network = ip.to_canonical();
        let prefix = if network.is_ipv4() { 32 } else { 128 };

        Self { network, prefix }
    }
}

impl FromStr for TrustedProxy {
    type Err = crate::Error;

    fn from_str(value: &str) -> crate::Result<Self> {
        let Some((address, prefix)) = value.split_once('/') else {
            return Ok(value.parse::<IpAddr>()?.into());
        };

        let network = address.parse::<IpAddr>()?;

        if prefix.is_empty() || !prefix.bytes().all(|byte| byte.is_ascii_digit()) {
            bail!("invalid CIDR prefix: {prefix}");
        }

        let prefix = prefix.parse::<u8>()?;
        let max_prefix = if network.is_ipv4() { 32 } else { 128 };

        if prefix > max_prefix {
            bail!("invalid CIDR prefix length: {prefix}");
        }

        if network_address(network, prefix) != network {
            bail!("CIDR network has non-zero host bits: {value}");
        }

        // A valid IPv4-mapped IPv6 network musst ahve a prefix of at least
        // 96 bits, otherwise the host-bit validation above would reject it.
        if let IpAddr::V6(address) = network
            && let Some(mapped) = address.to_ipv4_mapped()
        {
            return Ok(Self {
                network: IpAddr::V4(mapped),
                prefix: prefix - 96,
            });
        }

        Ok(Self { network, prefix })
    }
}

impl std::fmt::Display for TrustedProxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let max_prefix = if self.network.is_ipv4() { 32 } else { 128 };

        if self.prefix == max_prefix {
            write!(f, "{}", self.network)
        } else {
            write!(f, "{}/{}", self.network, self.prefix)
        }
    }
}

impl serde::Serialize for TrustedProxy {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for TrustedProxy {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = <String as serde::Deserialize>::deserialize(deserializer)?;

        value.parse().map_err(serde::de::Error::custom)
    }
}

impl TrustedProxy {
    /// Returns whether the given IP address belongs to this proxy network.
    #[must_use]
    pub fn contains(&self, ip: IpAddr) -> bool {
        let ip = ip.to_canonical();

        if self.network.is_ipv4() != ip.is_ipv4() {
            return false;
        }

        network_address(ip, self.prefix) == self.network
    }
}

/// Returns the network address by clearing the host bits.
fn network_address(ip: IpAddr, prefix: u8) -> IpAddr {
    match ip {
        IpAddr::V4(address) => {
            let mask = u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0);

            IpAddr::V4(Ipv4Addr::from(u32::from(address) & mask))
        }
        IpAddr::V6(address) => {
            let mask = u128::MAX.checked_shl(128 - u32::from(prefix)).unwrap_or(0);

            IpAddr::V6(Ipv6Addr::from(u128::from(address) & mask))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn exact_ipv4_address() {
        let proxy: TrustedProxy = "192.0.2.1".parse().unwrap();

        assert!(proxy.contains("192.0.2.1".parse().unwrap()));
        assert!(!proxy.contains("192.0.2.2".parse().unwrap()));
    }

    #[test]
    fn exact_ipv6_address() {
        let proxy: TrustedProxy = "2001:db8::1".parse().unwrap();

        assert!(proxy.contains("2001:db8::1".parse().unwrap()));
        assert!(!proxy.contains("2001:db8::2".parse().unwrap()));
    }

    #[test]
    fn ipv4_cidr_boundaries() {
        let proxy: TrustedProxy = "192.0.2.0/24".parse().unwrap();

        for address in ["192.0.2.0", "192.0.2.1", "192.0.2.255"] {
            assert!(proxy.contains(address.parse().unwrap()), "{address}");
        }

        for address in ["192.0.1.255", "192.0.3.0"] {
            assert!(!proxy.contains(address.parse().unwrap()), "{address}");
        }
    }

    #[test]
    fn ipv6_cidr_boundaries() {
        let proxy: TrustedProxy = "2001:db8::/64".parse().unwrap();

        assert!(proxy.contains("2001:db8::1".parse().unwrap()));
        assert!(proxy.contains("2001:db8::ffff".parse().unwrap()));
        assert!(!proxy.contains("2001:db8:0:1::".parse().unwrap()));
    }

    #[test]
    fn ipv4_mapped_ipv6_address() {
        let proxy: TrustedProxy = "192.0.2.0/24".parse().unwrap();

        assert!(proxy.contains("::ffff:192.0.2.1".parse().unwrap()));
        assert!(!proxy.contains("::ffff:192.0.3.1".parse().unwrap()));
    }

    #[test]
    fn ipv4_mapped_ipv6_network() {
        let proxy: TrustedProxy = "::ffff:192.0.2.0/120".parse().unwrap();

        assert!(proxy.contains("192.0.2.1".parse().unwrap()));
        assert!(proxy.contains("::ffff:192.0.2.1".parse().unwrap()));
        assert!(!proxy.contains("192.0.3.1".parse().unwrap()));
    }

    #[test]
    fn zero_prefix_keeps_address_families_separate() {
        let ipv4: TrustedProxy = "0.0.0.0/0".parse().unwrap();
        let ipv6: TrustedProxy = "::/0".parse().unwrap();

        assert!(ipv4.contains("192.0.2.1".parse().unwrap()));
        assert!(!ipv4.contains("2001:db8::1".parse().unwrap()));

        assert!(ipv6.contains("2001:db8::1".parse().unwrap()));
        assert!(!ipv6.contains("192.0.2.1".parse().unwrap()));
    }

    #[test]
    fn serialization_round_trip() {
        for value in [
            "192.0.2.1",
            "192.0.2.0/24",
            "2001:db8::1",
            "2001:db8::/64",
            "0.0.0.0/0",
            "::/0",
        ] {
            let proxy: TrustedProxy = value.parse().unwrap();
            let serialized = serde_json::to_string(&proxy).unwrap();

            assert_eq!(serialized, format!("\"{value}\""));

            let deserialized: TrustedProxy = serde_json::from_str(&serialized).unwrap();

            assert_eq!(proxy, deserialized);
        }
    }

    #[test]
    fn deserialization_rejects_invalid_networks() {
        for value in [
            "\"192.0.2.0/33\"",
            "\"2001:db8::/129\"",
            "\"192.0.2.1/24\"",
            "\"invalid\"",
            "123",
            "null",
            "{}",
        ] {
            assert!(
                serde_json::from_str::<TrustedProxy>(value).is_err(),
                "accepted invalid configuration: {value}"
            );
        }
    }

    #[test]
    fn full_length_prefixes_match_exact_addresses() {
        let ipv4: TrustedProxy = "192.0.2.1/32".parse().unwrap();
        let ipv6: TrustedProxy = "2001:db8::1/128".parse().unwrap();

        assert!(ipv4.contains("192.0.2.1".parse().unwrap()));
        assert!(!ipv4.contains("192.0.2.2".parse().unwrap()));

        assert!(ipv6.contains("2001:db8::1".parse().unwrap()));
        assert!(!ipv6.contains("2001:db8::2".parse().unwrap()));
    }

    #[test]
    fn non_octet_aligned_prefixes() {
        let ipv4: TrustedProxy = "192.0.2.128/25".parse().unwrap();

        assert!(ipv4.contains("192.0.2.128".parse().unwrap()));
        assert!(ipv4.contains("192.0.2.255".parse().unwrap()));
        assert!(!ipv4.contains("192.0.2.127".parse().unwrap()));

        let ipv6: TrustedProxy = "2001:db8::/65".parse().unwrap();

        assert!(ipv6.contains("2001:db8:0:0:7fff::".parse().unwrap()));
        assert!(!ipv6.contains("2001:db8:0:0:8000::".parse().unwrap()));
    }

    #[test]
    fn mapped_addresses_follow_canonical_address_family() {
        let ipv4: TrustedProxy = "0.0.0.0/0".parse().unwrap();
        let ipv6: TrustedProxy = "::/0".parse().unwrap();

        let mapped: IpAddr = "::ffff:192.0.2.1".parse().unwrap();

        assert!(ipv4.contains(mapped));
        assert!(!ipv6.contains(mapped));
    }

    #[test]
    fn mapped_network_at_prefix_boundary() {
        let proxy: TrustedProxy = "::ffff:0:0/96".parse().unwrap();

        assert!(proxy.contains("192.0.2.1".parse().unwrap()));
        assert!(proxy.contains("::ffff:192.0.2.1".parse().unwrap()));
        assert!(!proxy.contains("2001:db8::1".parse().unwrap()));
        assert_eq!(proxy.to_string(), "0.0.0.0/0");
    }

    proptest! {
        #[test]
        fn prop_trusted_proxy_parse_never_panics(value in any::<String>()) {
            if let Ok(proxy) = value.parse::<TrustedProxy>() {
                let round_trip = proxy.to_string().parse::<TrustedProxy>();

                prop_assert_eq!(round_trip.ok(), Some(proxy));
            }
        }

        #[test]
        fn prop_ipv4_cidr_matches_prefix(
            address in any::<u32>(),
            candidate in any::<u32>(),
            prefix in 0u8..=32,
        ) {
            let network = if prefix == 0 {
                0
            } else {
                (address >> (32 - prefix)) << (32 - prefix)
            };

            let value = format!("{}/{prefix}", Ipv4Addr::from(network));
            let proxy: TrustedProxy = value.parse().unwrap();

            let expected =
                (network ^ candidate).leading_zeros() >= u32::from(prefix);

            prop_assert!(proxy.contains(Ipv4Addr::from(address).into()));
            prop_assert_eq!(
                proxy.contains(Ipv4Addr::from(candidate).into()),
                expected
            );
        }
    }

    #[test]
    fn invalid_networks_are_rejected() {
        for value in [
            "192.0.2.0/33",
            "2001:db8::/129",
            "192.0.2.0/",
            "192.0.2.1/24",
            "::ffff:192.0.2.0/80",
            "invalid",
            "192.0.2.0/+24",
            "192.0.2.0/-1",
            "192.0.2.0/24/24",
            "192.0.2.0/ 24",
            "::ffff:0:0/95",
        ] {
            assert!(
                value.parse::<TrustedProxy>().is_err(),
                "accepted invalid network: {value}"
            );
        }
    }
}
