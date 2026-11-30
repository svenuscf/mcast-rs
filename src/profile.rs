use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr};

use crate::protocol::HEADER_LEN;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub schema_version: u32,
    pub group: Ipv4Addr,
    pub port: u16,
    pub interface: String,
    pub source: Ipv4Addr,
    pub ttl: u32,
    pub payload_bytes: usize,
    pub pps: u32,
    pub packets: u64,
    pub drain_ms: u64,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            schema_version: 1,
            group: Ipv4Addr::new(239, 10, 10, 1),
            port: 5000,
            interface: String::new(),
            source: Ipv4Addr::UNSPECIFIED,
            ttl: 15,
            payload_bytes: 256,
            pps: 10,
            packets: 1000,
            drain_ms: 1000,
        }
    }
}

pub fn interfaces() -> Result<Vec<(String, Ipv4Addr)>> {
    Ok(if_addrs::get_if_addrs()?
        .into_iter()
        .filter_map(|i| match i.ip() {
            IpAddr::V4(ip) => Some((i.name, ip)),
            _ => None,
        })
        .collect())
}

impl Profile {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.schema_version == 1, "Unsupported profile version");
        ensure!(self.group.is_multicast(), "Group must be IPv4 multicast");
        ensure!(
            self.group.octets()[0] != 232,
            "SSM is not implemented in this prototype; use an ASM group"
        );
        ensure!(
            self.group.octets()[0..3] != [224, 0, 0],
            "Link-local protocol groups are not test groups"
        );
        ensure!(
            self.port >= 1024,
            "Prototype uses unprivileged UDP ports 1024–65535"
        );
        ensure!((1..=255).contains(&self.ttl), "TTL must be 1–255");
        ensure!(
            (HEADER_LEN..=1472).contains(&self.payload_bytes),
            "Payload must be {HEADER_LEN}–1472 bytes (1500-byte IPv4 MTU assumption)"
        );
        ensure!(
            (1..=100_000).contains(&self.pps),
            "Prototype PPS must be 1–100000; this is not a throughput guarantee"
        );
        ensure!(
            (1..=10_000_000).contains(&self.packets),
            "Finite packet count must be 1–10000000"
        );
        ensure!(
            (100..=30_000).contains(&self.drain_ms),
            "Drain must be 100–30000 ms"
        );
        ensure!(
            !self.interface.is_empty() && !self.source.is_unspecified(),
            "Choose an interface and its source IPv4 address"
        );
        Ok(())
    }

    pub fn validate_host(&self) -> Result<()> {
        self.validate()?;
        if !interfaces()?.contains(&(self.interface.clone(), self.source)) {
            bail!(
                "{} / {} is not a local interface/address pair",
                self.interface,
                self.source
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_ambiguous_or_unsupported_profiles() {
        let mut p = Profile::default();
        assert!(p.validate().is_err());
        p.interface = "test".into();
        p.source = Ipv4Addr::LOCALHOST;
        assert!(p.validate().is_ok());
        p.group = Ipv4Addr::new(232, 1, 1, 1);
        assert!(p.validate().is_err());
        p.group = Ipv4Addr::new(239, 1, 1, 1);
        p.payload_bytes = HEADER_LEN - 1;
        assert!(p.validate().is_err());
        p.payload_bytes = 256;
        p.pps = 0;
        assert!(p.validate().is_err());
    }
}
