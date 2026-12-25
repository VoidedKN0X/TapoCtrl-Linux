// SPDX-License-Identifier: GPL-3.0-only
//! A network range typed for "Scan a network range" (ScanRange.kt): CIDR, at most a /22 (1022
//! addresses), entirely inside 10/8, 172.16/12, 192.168/16 or 100.64/10.

use std::net::{IpAddr, Ipv4Addr};

use crate::net::lan;

#[derive(Clone, Debug, PartialEq)]
pub struct ScanRange {
    network: u32,
    pub prefix: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Parsed {
    Ok(ScanRange),
    /// Not "address/prefix".
    Invalid,
    /// Larger than a /22.
    TooLarge,
    /// Not inside a private block.
    NotPrivate,
}

pub const SMALLEST_PREFIX: u32 = 22;

impl ScanRange {
    /// The range in normal form, such as "192.168.0.0/24".
    pub fn text(&self) -> String {
        format!("{}/{}", Ipv4Addr::from(self.network), self.prefix)
    }

    fn host_range(&self) -> (u64, u64) {
        let count = 1u64 << (32 - self.prefix);
        let n = self.network as u64;
        if self.prefix >= 31 { (n, n + count) } else { (n + 1, n + count - 1) }
    }

    pub fn size(&self) -> usize {
        let (a, b) = self.host_range();
        (b - a) as usize
    }

    /// The addresses probed: all but the network and broadcast address, for /30 and larger.
    pub fn hosts(&self) -> Vec<Ipv4Addr> {
        let (a, b) = self.host_range();
        (a..b).map(|v| Ipv4Addr::from(v as u32)).collect()
    }

    pub fn parse(input: &str) -> Parsed {
        let t: String = input.trim().chars().filter(|c| *c != ' ').collect();
        let Some((addr, prefix)) = t.split_once('/') else { return Parsed::Invalid };
        let parts: Vec<&str> = addr.split('.').collect();
        if parts.len() != 4 || prefix.is_empty() || prefix.len() > 2 || !prefix.bytes().all(|b| b.is_ascii_digit()) {
            return Parsed::Invalid;
        }
        let mut v: u32 = 0;
        for p in &parts {
            if p.is_empty() || p.len() > 3 || !p.bytes().all(|b| b.is_ascii_digit()) {
                return Parsed::Invalid;
            }
            let n: u32 = p.parse().unwrap_or(999);
            if n > 255 {
                return Parsed::Invalid;
            }
            v = (v << 8) | n;
        }
        let prefix: u32 = prefix.parse().unwrap_or(99);
        if prefix > 32 {
            return Parsed::Invalid;
        }
        if prefix < SMALLEST_PREFIX {
            return Parsed::TooLarge;
        }
        let mask = if prefix == 0 { 0 } else { u32::MAX << (32 - prefix) };
        let network = v & mask;
        let last = network as u64 + (1u64 << (32 - prefix)) - 1;
        let mut allowed = vec![(0x0A00_0000u32, 8u32), (0xAC10_0000, 12), (0xC0A8_0000, 16), (0x6440_0000, 10)];
        if lan::test_loopback() {
            allowed.push((0x7F00_0000, 8));
        }
        let inside = allowed.iter().any(|(block, bits)| {
            let bm = u32::MAX << (32 - bits);
            network & bm == *block && (last as u32) & bm == *block
        });
        if !inside {
            return Parsed::NotPrivate;
        }
        let r = ScanRange { network, prefix };
        if r.hosts().iter().any(|h| !lan::is_private(&IpAddr::V4(*h))) {
            return Parsed::NotPrivate;
        }
        Parsed::Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(s: &str) -> ScanRange {
        match ScanRange::parse(s) {
            Parsed::Ok(r) => r,
            other => panic!("{s}: {other:?}"),
        }
    }

    #[test]
    fn ranges() {
        let r = ok("192.168.0.77/24");
        assert_eq!(r.text(), "192.168.0.0/24");
        assert_eq!(r.size(), 254);
        assert_eq!(r.hosts()[0], Ipv4Addr::new(192, 168, 0, 1));
        assert_eq!(ok("10.0.0.0/22").size(), 1022);
        assert_eq!(ok("10.0.0.5/32").hosts(), vec![Ipv4Addr::new(10, 0, 0, 5)]);
        assert_eq!(ok("100.64.0.0/30").size(), 2);
        assert_eq!(ScanRange::parse("10.0.0.0/21"), Parsed::TooLarge);
        assert_eq!(ScanRange::parse("8.8.8.0/24"), Parsed::NotPrivate);
        assert_eq!(ScanRange::parse("172.32.0.0/24"), Parsed::NotPrivate);
        assert_eq!(ScanRange::parse("192.168.0.0"), Parsed::Invalid);
        assert_eq!(ScanRange::parse("192.168.0.0/33"), Parsed::Invalid);
        assert_eq!(ScanRange::parse("192.168.0.300/24"), Parsed::Invalid);
        assert_eq!(ScanRange::parse(" 192.168.0.0 / 24 "), Parsed::Ok(ScanRange { network: 0xC0A80000, prefix: 24 }));
    }
}
