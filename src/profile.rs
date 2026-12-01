use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr};
use uuid::Uuid;

use crate::protocol::HEADER_LEN;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    #[default]
    Local,
    Sender,
    Receiver,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    pub schema_version: u32,
    pub run_id: Uuid,
    pub group: Ipv4Addr,
    pub port: u16,
    pub sender_source: Ipv4Addr,
    pub payload_bytes: usize,
    pub packets: u64,
    pub pps: u32,
    pub ttl: u32,
    pub drain_ms: u64,
    #[serde(default)]
    pub dscp: u8,
}

impl Session {
    pub fn from_sender(p: &Profile) -> Self {
        Self {
            schema_version: 1,
            run_id: Uuid::new_v4(),
            group: p.group,
            port: p.port,
            sender_source: p.source,
            payload_bytes: p.payload_bytes,
            packets: p.packets,
            pps: p.pps,
            ttl: p.ttl,
            drain_ms: p.drain_ms,
            dscp: p.dscp,
        }
    }

    pub fn apply(&self, p: &mut Profile) {
        p.group = self.group;
        p.port = self.port;
        p.payload_bytes = self.payload_bytes;
        p.packets = self.packets;
        p.pps = self.pps;
        p.ttl = self.ttl;
        p.drain_ms = self.drain_ms;
        p.dscp = self.dscp;
        p.session = Some(self.clone());
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
    #[serde(default)]
    pub dscp: u8,
    #[serde(default)]
    pub role: Role,
    #[serde(default)]
    pub session: Option<Session>,
    #[serde(default)]
    pub coordinated: bool,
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
            dscp: 0,
            role: Role::Local,
            session: None,
            coordinated: false,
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
        ensure!(
            !self.coordinated || self.role != Role::Local,
            "Coordinated runs require a sender or receiver role"
        );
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
        ensure!(self.dscp <= 63, "DSCP must be 0–63");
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
        if self.role != Role::Local {
            let s = self.session.as_ref().ok_or_else(|| {
                anyhow::anyhow!(
                    "Export [e] or load [o] a shared session before starting a network role"
                )
            })?;
            ensure!(
                s.schema_version == 1 && !s.run_id.is_nil(),
                "Invalid shared session version/run ID"
            );
            ensure!(
                s.group == self.group
                    && s.port == self.port
                    && s.payload_bytes == self.payload_bytes
                    && s.packets == self.packets
                    && s.pps == self.pps
                    && s.ttl == self.ttl
                    && s.drain_ms == self.drain_ms
                    && s.dscp == self.dscp,
                "Stream differs from shared session; export a fresh session or reload the receiver session"
            );
            ensure!(
                !s.sender_source.is_unspecified()
                    && !s.sender_source.is_multicast()
                    && !s.sender_source.is_broadcast(),
                "Session needs a unicast sender IPv4 address"
            );
            if self.role == Role::Sender {
                ensure!(
                    s.sender_source == self.source,
                    "Sender address changed; export a fresh session"
                );
            }
        }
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
    fn shared_session_keeps_sender_identity_separate_from_receiver_interface() {
        let mut tx = Profile {
            interface: "eth0".into(),
            source: Ipv4Addr::new(192, 0, 2, 1),
            ..Profile::default()
        };
        let session = Session::from_sender(&tx);
        tx.role = Role::Sender;
        tx.session = Some(session.clone());
        assert!(tx.validate().is_ok());
        let mut rx = Profile {
            interface: "eth1".into(),
            source: Ipv4Addr::new(192, 0, 2, 2),
            role: Role::Receiver,
            ..Profile::default()
        };
        session.apply(&mut rx);
        assert!(rx.validate().is_ok());
        assert_ne!(rx.source, rx.session.as_ref().unwrap().sender_source);
        rx.packets += 1;
        assert!(
            rx.validate().is_err(),
            "Receiver must not silently change the expected range"
        );
        tx.source = Ipv4Addr::new(192, 0, 2, 3);
        assert!(
            tx.validate().is_err(),
            "Sender cannot silently change identity"
        );
    }

    #[test]
    fn network_roles_require_an_explicit_session() {
        let mut p = Profile {
            interface: "eth0".into(),
            source: Ipv4Addr::LOCALHOST,
            role: Role::Sender,
            ..Profile::default()
        };
        assert!(p.validate().is_err());
        p.role = Role::Receiver;
        assert!(p.validate().is_err());
    }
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
