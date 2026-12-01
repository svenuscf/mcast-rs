//! A collection of independently coordinated multicast streams.
//! Existing controller workers retain ownership of measurement and evidence.
use crate::{
    agent::ProcessLock,
    controller::{self, Action, Config, Endpoint, Transport, View},
    engine,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub id: String,
    pub config: PathBuf,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub schema_version: u32,
    pub state_dir: PathBuf,
    pub streams: Vec<Entry>,
}

pub fn load(path: &Path) -> Result<Project> {
    let project: Project = engine::read_json(path)?;
    ensure!(
        project.schema_version == 1 && !project.streams.is_empty(),
        "Console needs at least one named stream"
    );
    ensure!(
        project.state_dir.is_absolute() && project.state_dir != Path::new("/"),
        "Console state_dir must be a dedicated absolute directory"
    );
    let (mut names, mut ports, mut roots, mut agents) = (
        HashSet::new(),
        HashSet::new(),
        HashSet::new(),
        HashSet::new(),
    );
    for entry in &project.streams {
        ensure!(
            valid_id(&entry.id) && names.insert(&entry.id),
            "Stream names must be unique simple names of at most 64 characters"
        );
        ensure!(
            entry.config.is_absolute(),
            "Stream config paths must be absolute"
        );
        let config: Config = engine::read_json(&entry.config)?;
        config.validate()?;
        ensure!(
            config.state_dir.is_absolute() && roots.insert(config.state_dir.clone()),
            "Each stream requires its own absolute controller state_dir"
        );
        ensure!(
            ports.insert(config.stream.port),
            "Each stream needs a distinct UDP port in this socket implementation"
        );
        for endpoint in config.endpoints() {
            ensure!(
                agents.insert(serde_json::to_string(&endpoint.transport)?),
                "Streams must not share an agent control root"
            );
        }
    }
    Ok(project)
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id != "all"
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
pub fn create(base: &Path, path: &Path) -> Result<()> {
    ensure!(!path.exists(), "Console config already exists");
    let base = fs::canonicalize(base)?;
    let config: Config = engine::read_json(&base)?;
    config.validate()?;
    ensure!(
        config.state_dir.is_absolute(),
        "Base controller state_dir must be absolute"
    );
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let parent = fs::canonicalize(parent)?;
    let project = Project {
        schema_version: 1,
        state_dir: parent.join(format!("console-{}", Uuid::new_v4())),
        streams: vec![Entry {
            id: "stream-1".into(),
            config: base,
        }],
    };
    engine::write_json(path, &project)
}
pub fn ensure(project: &Project, path: &Path) -> Result<Vec<PathBuf>> {
    let path = fs::canonicalize(path)?;
    project
        .streams
        .iter()
        .map(|s| {
            let config: Config = engine::read_json(&s.config)?;
            let owner = config.state_dir.join("console-owner.json");
            if owner.exists() {
                let old: PathBuf = engine::read_json(&owner)?;
                ensure!(
                    old == path,
                    "This stream already belongs to console {}",
                    old.display()
                );
            }
            let root = controller::ensure_worker(&s.config)?;
            engine::write_json(&owner, &path)?;
            Ok(root)
        })
        .collect()
}

/// Apply cross-stream ownership and socket constraints to Setup/Endpoint changes.
pub fn validate_config(root: &Path, next: &Config) -> Result<()> {
    let owner = root.join("console-owner.json");
    if !owner.exists() {
        return Ok(());
    }
    let path: PathBuf = engine::read_json(&owner)?;
    let project: Project = engine::read_json(&path)?;
    let targets = next
        .endpoints()
        .iter()
        .map(|e| serde_json::to_string(&e.transport))
        .collect::<std::result::Result<HashSet<_>, _>>()?;
    for stream in project.streams {
        let other: Config = engine::read_json(&stream.config)?;
        if other.state_dir == next.state_dir {
            continue;
        }
        ensure!(
            other.stream.port != next.stream.port,
            "UDP port is already assigned to stream {}",
            stream.id
        );
        for e in other.endpoints() {
            ensure!(
                !targets.contains(&serde_json::to_string(&e.transport)?),
                "Agent control root belongs to stream {}",
                stream.id
            );
        }
    }
    Ok(())
}
pub fn snapshot(entry: &Entry) -> Result<View> {
    let config: Config = engine::read_json(&entry.config)?;
    engine::read_json(&config.state_dir.join("snapshot.json"))
}
pub fn command(entry: &Entry, action: Action) -> Result<Uuid> {
    let config: Config = engine::read_json(&entry.config)?;
    let root = controller::ensure_worker(&entry.config)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !root.join("snapshot.json").exists() {
        ensure!(Instant::now() < deadline, "Controller did not start");
        thread::sleep(Duration::from_millis(25));
    }
    ensure!(
        config.state_dir.is_absolute(),
        "Expected absolute controller directory"
    );
    controller::submit(&root, action)
}
pub fn isolate_endpoint(endpoint: &mut Endpoint, namespace: &str) {
    let root = match &mut endpoint.transport {
        Transport::Docker { root, .. }
        | Transport::Ssh { root, .. }
        | Transport::Local { root } => root,
    };
    *root = root.join(namespace);
}
/// Create a new stream from a template, with disjoint agent and controller roots.
/// It does not start traffic or change another stream's registry.
pub fn add(
    path: &Path,
    template: usize,
    id: &str,
    mut sender: Endpoint,
    group: std::net::Ipv4Addr,
    port: u16,
) -> Result<()> {
    let mut project = load(path)?;
    fs::create_dir_all(&project.state_dir)?;
    let _lock = ProcessLock::acquire(&project.state_dir.join("edit.lock"))?;
    // Re-read under the mutation lock to avoid losing another editor's addition.
    project = load(path)?;
    ensure!(
        valid_id(id) && !project.streams.iter().any(|s| s.id == id),
        "Choose a unique simple stream name"
    );
    let mut config: Config = engine::read_json(
        &project
            .streams
            .get(template)
            .context("Missing template stream")?
            .config,
    )?;
    config.sender = sender.clone();
    config.stream.group = group;
    config.stream.port = port;
    let namespace = format!("console-{id}-{}", Uuid::new_v4());
    isolate_endpoint(&mut sender, &namespace);
    config.sender = sender;
    for endpoint in &mut config.receivers {
        isolate_endpoint(endpoint, &namespace);
    }
    let dir = project.state_dir.join("streams").join(id);
    // A prior interrupted addition is retained; never overwrite its state.
    ensure!(
        !dir.exists(),
        "Stream directory already exists; choose another name"
    );
    config.state_dir = dir.join("controller");
    config.validate()?;
    ensure!(
        !project
            .streams
            .iter()
            .any(|s| engine::read_json::<Config>(&s.config).is_ok_and(|c| c.stream.port == port)),
        "Each stream requires a distinct UDP port"
    );
    fs::create_dir_all(&dir)?;
    let config_path = dir.join("config.json");
    engine::write_json(&config_path, &config)?;
    project.streams.push(Entry {
        id: id.into(),
        config: config_path.clone(),
    });
    engine::write_json(path, &project)?;
    ensure(&project, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn console_rejects_shared_ports_and_agent_ownership() {
        let dir = std::env::temp_dir().join(format!("mcast-console-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let first = dir.join("first.json");
        let second = dir.join("second.json");
        let config = serde_json::json!({"schema_version":1,"state_dir":dir.join("first"),
            "sender":{"id":"tx","interface":"eth0","source":"192.0.2.1","transport":{"kind":"local","root":dir.join("agent-tx")}},
            "receivers":[{"id":"rx","interface":"eth0","source":"192.0.2.2","transport":{"kind":"local","root":dir.join("agent-rx")}}],
            "stream":{"group":"239.1.1.1","port":5000,"ttl":1,"payload_bytes":256,"pps":100,"packets":100,"drain_ms":500},
            "rpc_timeout_ms":1000,"readiness_timeout_ms":5000});
        engine::write_json(&first, &config).unwrap();
        let mut other: Config = serde_json::from_value(config).unwrap();
        other.state_dir = dir.join("second");
        other.stream.port = 5001;
        isolate_endpoint(&mut other.sender, "second");
        isolate_endpoint(&mut other.receivers[0], "second");
        engine::write_json(&second, &other).unwrap();
        let project = Project {
            schema_version: 1,
            state_dir: dir.join("console"),
            streams: vec![
                Entry {
                    id: "prices".into(),
                    config: first.clone(),
                },
                Entry {
                    id: "orders".into(),
                    config: second.clone(),
                },
            ],
        };
        let path = dir.join("console.json");
        engine::write_json(&path, &project).unwrap();
        assert!(load(&path).is_ok());
        other.stream.port = 5000;
        engine::write_json(&second, &other).unwrap();
        assert!(load(&path).is_err());
        other.stream.port = 5001;
        let first_config: Config = engine::read_json(&first).unwrap();
        other.sender.transport = first_config.sender.transport;
        engine::write_json(&second, &other).unwrap();
        assert!(load(&path).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn stream_names_cannot_escape_the_project_directory() {
        for bad in ["", "all", "../escape", "a/b", "a b", "a\n"] {
            assert!(!valid_id(bad));
        }
        assert!(valid_id("market-data_2"));
    }
    #[test]
    fn stream_clone_preserves_network_identity_and_separates_agent_roots() {
        let mut e = Endpoint {
            id: "rx1".into(),
            interface: "eth0".into(),
            source: "192.0.2.2".parse().unwrap(),
            transport: Transport::Ssh {
                host: "test@host".into(),
                executable: "mcast-rs".into(),
                container: None,
                root: "/work/runs".into(),
            },
        };
        isolate_endpoint(&mut e, "console-prices-unique");
        if let Transport::Ssh { root, host, .. } = &e.transport {
            assert_eq!(root, Path::new("/work/runs/console-prices-unique"));
            assert_eq!(host, "test@host");
        } else {
            panic!("Transport changed");
        }
        assert_eq!(e.source.to_string(), "192.0.2.2");
    }
}
