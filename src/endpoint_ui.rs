//! Shared endpoint forms and measured packet rates for operator views.
use crate::{
    controller::{Endpoint, Transport, View},
    profile::Role,
};
use anyhow::{Result, bail};
use ratatui::crossterm::event::KeyCode;
use std::{collections::HashMap, path::PathBuf};
use uuid::Uuid;

pub fn target(endpoint: &Endpoint) -> String {
    match &endpoint.transport {
        Transport::Docker { container, .. } => format!("docker:{container}"),
        Transport::Ssh {
            host, container, ..
        } => match container {
            Some(c) => format!("{host}/{c}"),
            None => host.clone(),
        },
        Transport::Local { .. } => "this host".into(),
    }
}

pub const FIELDS: [&str; 8] = [
    "Endpoint name",
    "Transport: docker/ssh/local",
    "SSH host (user@host)",
    "Container (optional for SSH)",
    "Multicast interface",
    "Multicast local IPv4",
    "Agent state directory",
    "SSH executable",
];
#[derive(Clone)]
pub struct Form {
    pub values: Vec<String>,
    pub selected: usize,
    pub editing: Option<String>,
}
impl Form {
    pub fn endpoint(endpoint: &Endpoint) -> Self {
        let (kind, host, container, root, executable) = match &endpoint.transport {
            Transport::Docker { container, root } => (
                "docker",
                "".into(),
                container.clone(),
                root.clone(),
                "mcast-rs".into(),
            ),
            Transport::Ssh {
                host,
                container,
                root,
                executable,
            } => (
                "ssh",
                host.clone(),
                container.clone().unwrap_or_default(),
                root.clone(),
                executable.clone(),
            ),
            Transport::Local { root } => (
                "local",
                "".into(),
                "".into(),
                root.clone(),
                "mcast-rs".into(),
            ),
        };
        Self {
            values: vec![
                endpoint.id.clone(),
                kind.into(),
                host,
                container,
                endpoint.interface.clone(),
                endpoint.source.to_string(),
                root.to_string_lossy().into_owned(),
                executable,
            ],
            selected: 0,
            editing: None,
        }
    }
    pub fn build_endpoint(&self) -> Result<Endpoint> {
        let v = &self.values;
        let root = PathBuf::from(v[6].trim());
        let transport = match v[1].trim() {
            "docker" => Transport::Docker {
                container: v[3].trim().into(),
                root,
            },
            "ssh" => Transport::Ssh {
                host: v[2].trim().into(),
                executable: v[7].trim().into(),
                root,
                container: if v[3].trim().is_empty() {
                    None
                } else {
                    Some(v[3].trim().into())
                },
            },
            "local" => Transport::Local { root },
            _ => bail!("Transport must be docker, ssh or local"),
        };
        Ok(Endpoint {
            id: v[0].trim().into(),
            interface: v[4].trim().into(),
            source: v[5].trim().parse()?,
            transport,
        })
    }
    /// Returns true when Esc closes the form; Esc during editing only cancels that edit.
    pub fn key(&mut self, key: KeyCode) -> bool {
        if let Some(mut text) = self.editing.take() {
            match key {
                KeyCode::Esc => {}
                KeyCode::Enter => self.values[self.selected] = text,
                KeyCode::Backspace => {
                    text.pop();
                    self.editing = Some(text);
                }
                KeyCode::Char(c) => {
                    text.push(c);
                    self.editing = Some(text);
                }
                _ => self.editing = Some(text),
            }
        } else {
            match key {
                KeyCode::Esc => return true,
                KeyCode::Down | KeyCode::Tab => {
                    self.selected = (self.selected + 1) % self.values.len()
                }
                KeyCode::Up | KeyCode::BackTab => {
                    self.selected = (self.selected + self.values.len() - 1) % self.values.len()
                }
                KeyCode::Enter => self.editing = Some(self.values[self.selected].clone()),
                _ => {}
            }
        }
        false
    }
    pub fn lines(&self, labels: &[&str]) -> String {
        labels
            .iter()
            .enumerate()
            .map(|(i, label)| {
                format!(
                    " {} {:28} {}",
                    if i == self.selected { ">" } else { " " },
                    label,
                    if i == self.selected {
                        self.editing.as_ref().unwrap_or(&self.values[i])
                    } else {
                        &self.values[i]
                    }
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[derive(Default)]
pub struct Rates {
    run: Option<Uuid>,
    samples: HashMap<String, (u64, u64, Option<f64>)>,
}
impl Rates {
    pub fn update(&mut self, view: &View) {
        if self.run != view.run_id {
            self.samples.clear();
            self.run = view.run_id;
        }
        for endpoint in &view.endpoints {
            if let Some(s) = &endpoint.status {
                let count = if s.role == Role::Sender {
                    s.sent
                } else {
                    s.counters.unique
                };
                let sample = self.samples.entry(endpoint.id.clone()).or_insert((
                    s.updated_unix_ms,
                    count,
                    None,
                ));
                if s.updated_unix_ms > sample.0 {
                    let rate = if s.finished() {
                        0.0
                    } else {
                        count.saturating_sub(sample.1) as f64 * 1000.0
                            / (s.updated_unix_ms - sample.0) as f64
                    };
                    *sample = (s.updated_unix_ms, count, Some(rate));
                }
            }
        }
    }
    pub fn get(&self, id: &str) -> String {
        self.samples
            .get(id)
            .and_then(|s| s.2)
            .map_or("—".into(), |v| format!("{v:.0}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn endpoint_form_keeps_management_and_data_addresses_separate() {
        let e = Endpoint {
            id: "rx3".into(),
            interface: "eth1".into(),
            source: "192.0.2.3".parse().unwrap(),
            transport: Transport::Ssh {
                host: "user@management".into(),
                executable: "/opt/mcast-rs".into(),
                root: "/var/tmp/rx3".into(),
                container: None,
            },
        };
        let mut form = Form::endpoint(&e);
        form.selected = 2;
        form.key(KeyCode::Enter);
        form.key(KeyCode::Char('x'));
        form.key(KeyCode::Esc);
        assert_eq!(form.build_endpoint().unwrap(), e);
        form.values[5] = "192.0.2.4".into();
        let changed = form.build_endpoint().unwrap();
        assert_eq!(target(&changed), "user@management");
        assert_eq!(changed.source.to_string(), "192.0.2.4");
        assert!(!form.key(KeyCode::Enter));
        assert!(!form.key(KeyCode::Esc)); // cancel edit, not the whole form
        assert!(form.key(KeyCode::Esc));
    }
    #[test]
    fn rates_use_endpoint_time_and_clear_when_the_run_changes() {
        use crate::{
            controller::{Management, Stream},
            engine::{Manifest, Snapshot},
            profile::Profile,
        };
        let run = Uuid::new_v4();
        let mut snapshot = Snapshot::initial(&Manifest {
            schema_version: 1,
            run_id: run,
            profile: Profile {
                role: Role::Sender,
                ..Profile::default()
            },
        });
        snapshot.updated_unix_ms = 1000;
        snapshot.sent = 100;
        snapshot.state = "RUNNING".into();
        let mut view = View {
            stream: Stream {
                group: "239.1.1.1".parse().unwrap(),
                port: 5000,
                ttl: 1,
                pps: 200,
                payload_bytes: 256,
                packets: 1000,
                drain_ms: 500,
                dscp: 0,
            },
            management: Management::default(),
            telemetry_json_bytes: 0,
            evidence_json_bytes: 0,
            controller_id: Uuid::new_v4(),
            state: "RUNNING".into(),
            updated_unix_ms: 1000,
            run_id: Some(run),
            endpoints: vec![crate::controller::EndpointView {
                id: "tx".into(),
                role: Role::Sender,
                connected: true,
                ready: true,
                info: None,
                status: Some(snapshot),
                error: None,
                attempted: true,
                prepared: true,
                absent: false,
                polled_unix_ms: Some(1000),
                last_contact_unix_ms: Some(1000),
            }],
            expected_receivers: 1,
            ready_receivers: 1,
            delivery: "PENDING".into(),
            timing: "UNQUALIFIED".into(),
            overall: "INCONCLUSIVE".into(),
            message: String::new(),
            rounds: 1,
            report: None,
        };
        let mut rates = Rates::default();
        rates.update(&view);
        assert_eq!(rates.get("tx"), "—");
        let s = view.endpoints[0].status.as_mut().unwrap();
        s.updated_unix_ms = 1500;
        s.sent = 200;
        rates.update(&view);
        assert_eq!(rates.get("tx"), "200");
        rates.update(&view); // display refresh alone is not another measurement
        assert_eq!(rates.get("tx"), "200");
        view.run_id = Some(Uuid::new_v4());
        view.endpoints[0].status.as_mut().unwrap().sent = 0;
        rates.update(&view);
        assert_eq!(rates.get("tx"), "—");
    }
}
