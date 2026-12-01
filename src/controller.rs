use crate::{
    agent::{self, Info, Operation, ProcessLock, Reply, Request, Response, Status},
    engine::{self, Snapshot},
    profile::{Profile, Role, Session},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{BufReader, Write},
    net::Ipv4Addr,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Transport {
    Docker {
        container: String,
        root: PathBuf,
    },
    Ssh {
        host: String,
        executable: String,
        root: PathBuf,
        #[serde(default)]
        container: Option<String>,
    },
    Local {
        root: PathBuf,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
    pub id: String,
    pub interface: String,
    pub source: Ipv4Addr,
    pub transport: Transport,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stream {
    pub group: Ipv4Addr,
    pub port: u16,
    pub ttl: u32,
    pub payload_bytes: usize,
    pub pps: u32,
    pub packets: u64,
    pub drain_ms: u64,
    #[serde(default)]
    pub dscp: u8,
}

/// Rates count serialized JSON request + response bytes, not SSH/TCP overhead.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Management {
    pub poll_ms: u64,
    pub telemetry_bytes_per_sec: u64,
    pub evidence_bytes_per_sec: u64,
    pub ssh_dscp: Option<u8>,
}
impl Default for Management {
    fn default() -> Self {
        Self {
            poll_ms: 1000,
            telemetry_bytes_per_sec: 65536,
            evidence_bytes_per_sec: 262144,
            ssh_dscp: None,
        }
    }
}

/// Debt pacing permits one RPC immediately, then repays its actual byte cost.
/// Slow exchanges repay debt naturally; there is no accumulated burst credit.
#[derive(Default)]
struct Pacer {
    next: Option<Instant>,
}
impl Pacer {
    fn ready(&self, now: Instant) -> bool {
        self.next.is_none_or(|t| now >= t)
    }
    fn charge(&mut self, now: Instant, bytes: usize, rate: u64) {
        let base = self.next.unwrap_or(now).max(now);
        self.next = Some(base + Duration::from_secs_f64(bytes as f64 / rate as f64));
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub schema_version: u32,
    pub state_dir: PathBuf,
    pub sender: Endpoint,
    pub receivers: Vec<Endpoint>,
    pub stream: Stream,
    pub rpc_timeout_ms: u64,
    pub readiness_timeout_ms: u64,
    #[serde(default)]
    pub management: Management,
}

impl Config {
    pub fn endpoints(&self) -> Vec<&Endpoint> {
        std::iter::once(&self.sender)
            .chain(self.receivers.iter())
            .collect()
    }
    pub fn profile(&self, endpoint: &Endpoint, role: Role, session: Option<Session>) -> Profile {
        Profile {
            schema_version: 1,
            group: self.stream.group,
            port: self.stream.port,
            interface: endpoint.interface.clone(),
            source: endpoint.source,
            ttl: self.stream.ttl,
            payload_bytes: self.stream.payload_bytes,
            pps: self.stream.pps,
            packets: self.stream.packets,
            drain_ms: self.stream.drain_ms,
            dscp: self.stream.dscp,
            role,
            session,
            coordinated: true,
        }
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == 1,
            "Unsupported controller config version"
        );
        ensure!(
            !self.state_dir.as_os_str().is_empty() && self.state_dir != Path::new("/"),
            "Choose a dedicated controller state directory"
        );
        ensure!(
            !self.receivers.is_empty() && self.receivers.len() <= 1000,
            "Register 1–1000 receivers; the qualified scale is documented separately"
        );
        ensure!(
            (100..=10000).contains(&self.rpc_timeout_ms),
            "RPC timeout must be 100–10000 ms"
        );
        ensure!(
            (1000..=120000).contains(&self.readiness_timeout_ms),
            "Readiness timeout must be 1000–120000 ms"
        );
        ensure!(
            (100..=30000).contains(&self.management.poll_ms),
            "Poll interval must be 100–30000 ms"
        );
        ensure!(
            (1024..=100_000_000).contains(&self.management.telemetry_bytes_per_sec),
            "Telemetry budget must be 1024–100000000 JSON bytes/s"
        );
        ensure!(
            (1024..=100_000_000).contains(&self.management.evidence_bytes_per_sec),
            "Evidence budget must be 1024–100000000 JSON bytes/s"
        );
        ensure!(
            self.management.ssh_dscp.is_none_or(|d| d <= 63),
            "SSH DSCP must be 0–63 or null"
        );
        let mut names = HashSet::new();
        let mut targets = HashSet::new();
        let mut base = self.profile(&self.sender, Role::Sender, None);
        let session = Session::from_sender(&base);
        base.session = Some(session.clone());
        base.validate()?;
        for e in self.endpoints() {
            ensure!(
                valid_name(&e.id) && names.insert(&e.id),
                "Endpoint IDs must be unique, simple names (letters, digits, -, _) "
            );
            ensure!(
                !e.interface.is_empty() && !e.interface.contains(['\n', '\0']),
                "Invalid endpoint interface"
            );
            ensure!(
                targets.insert(serde_json::to_string(&e.transport)?),
                "Two endpoint IDs refer to the same agent control root"
            );
            match &e.transport {
                Transport::Docker { container, root } => {
                    ensure!(valid_container(container), "Invalid Docker container name");
                    validate_root(root)?;
                }
                Transport::Ssh {
                    host,
                    executable,
                    root,
                    container,
                } => {
                    ensure!(
                        !host.starts_with('-')
                            && !host.is_empty()
                            && host
                                .bytes()
                                .all(|c| c.is_ascii_alphanumeric() || b"@._:-[]".contains(&c)),
                        "Invalid SSH destination"
                    );
                    ensure!(
                        !executable.is_empty() && !executable.contains(['\n', '\0']),
                        "Invalid agent executable"
                    );
                    validate_root(root)?;
                    if let Some(c) = container {
                        ensure!(valid_container(c), "Invalid Docker container name");
                    }
                }
                Transport::Local { root } => validate_root(root)?,
            }
            self.profile(
                e,
                if e.id == self.sender.id {
                    Role::Sender
                } else {
                    Role::Receiver
                },
                Some(session.clone()),
            )
            .validate()?;
        }
        Ok(())
    }
}

fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
}
fn valid_container(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}
fn validate_root(p: &Path) -> Result<()> {
    ensure!(
        !p.as_os_str().is_empty()
            && p != Path::new("/")
            && !p.to_string_lossy().contains(['\n', '\0']),
        "Agent root must be a dedicated directory"
    );
    Ok(())
}
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub struct Client {
    child: Child,
    input: Option<ChildStdin>,
    replies: mpsc::Receiver<std::result::Result<Response, String>>,
    timeout: Duration,
    pub broken: bool,
    exchange_bytes: usize,
}
impl Client {
    fn connect(
        endpoint: &Endpoint,
        role: Role,
        logs: &Path,
        timeout: Duration,
        ssh_dscp: Option<u8>,
    ) -> Result<Self> {
        let role = if role == Role::Sender {
            "sender"
        } else {
            "receiver"
        };
        let mut cmd;
        match &endpoint.transport {
            Transport::Docker { container, root } => {
                cmd = Command::new("docker");
                cmd.args(["exec", "-i", container, "mcast-rs", "--agent", role])
                    .arg(root);
            }
            Transport::Local { root } => {
                cmd = Command::new(std::env::current_exe()?);
                cmd.args(["--agent", role]).arg(root);
            }
            Transport::Ssh {
                host,
                executable,
                root,
                container,
            } => {
                cmd = Command::new("ssh");
                cmd.args([
                    "-o",
                    "BatchMode=yes",
                    "-o",
                    "StrictHostKeyChecking=yes",
                    "-o",
                    "ConnectTimeout=5",
                ]);
                // OpenSSH numeric IPQoS is the whole DS field, not the 6-bit DSCP.
                if let Some(dscp) = ssh_dscp {
                    let tos = u16::from(dscp) << 2;
                    cmd.args(["-o", &format!("IPQoS={tos} {tos}")]);
                }
                // A reused master connection would ignore this connection's IPQoS.
                cmd.args(["-o", "ControlMaster=no", "-o", "ControlPath=none", host]);
                let mut args = vec![
                    executable.clone(),
                    "--agent".into(),
                    role.into(),
                    root.to_string_lossy().into_owned(),
                ];
                if let Some(c) = container {
                    args.splice(
                        0..0,
                        ["docker".into(), "exec".into(), "-i".into(), c.clone()],
                    );
                }
                cmd.arg(format!(
                    "exec {}",
                    args.iter().map(|s| quote(s)).collect::<Vec<_>>().join(" ")
                ));
            }
        }
        let log = File::options()
            .append(true)
            .create(true)
            .open(logs.join(format!("{}.log", endpoint.id)))?;
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(log)
            .spawn()?;
        let input = child.stdin.take().context("Agent stdin unavailable")?;
        let stdout = child.stdout.take().context("Agent stdout unavailable")?;
        let (send, replies) = mpsc::sync_channel(2);
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let response = match agent::read_frame(&mut reader) {
                    Ok(Some(bytes)) => serde_json::from_slice::<Response>(&bytes)
                        .map_err(|e| format!("Invalid agent response: {e}")),
                    Ok(None) => Err("Agent disconnected".into()),
                    Err(e) => Err(format!("{e:#}")),
                };
                let failed = response.is_err();
                if send.send(response).is_err() || failed {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            input: Some(input),
            replies,
            timeout,
            broken: false,
            exchange_bytes: 0,
        })
    }
    fn call(&mut self, controller: Uuid, operation: Operation) -> Result<Reply> {
        ensure!(!self.broken, "Agent connection is broken");
        let request = Request {
            protocol: agent::PROTOCOL,
            id: Uuid::new_v4(),
            controller,
            command: operation,
        };
        let mut bytes = serde_json::to_vec(&request)?;
        bytes.push(b'\n');
        ensure!(
            bytes.len() <= agent::MAX_FRAME,
            "Control request is oversized"
        );
        self.exchange_bytes = bytes.len();
        let exchange = (|| -> Result<Response> {
            self.input
                .as_mut()
                .context("Agent stdin is closed")?
                .write_all(&bytes)?;
            let response = self
                .replies
                .recv_timeout(self.timeout)
                .context("Agent response timed out/disconnected")?
                .map_err(anyhow::Error::msg)?;
            self.exchange_bytes += serde_json::to_vec(&response)?.len() + 1;
            ensure!(
                response.protocol == agent::PROTOCOL && response.id == request.id,
                "Agent response correlation/protocol mismatch"
            );
            Ok(response)
        })();
        match exchange {
            Ok(response) => response.result.map_err(anyhow::Error::msg),
            Err(e) => {
                self.broken = true;
                Err(e)
            }
        }
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        self.input.take();
        for _ in 0..50 {
            if self.child.try_wait().ok().flatten().is_some() {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EndpointView {
    pub id: String,
    pub role: Role,
    pub connected: bool,
    pub ready: bool,
    pub info: Option<Info>,
    pub status: Option<Snapshot>,
    pub error: Option<String>,
    pub attempted: bool,
    pub prepared: bool,
    pub absent: bool,
    #[serde(default)]
    pub polled_unix_ms: Option<u64>,
    #[serde(default)]
    pub last_contact_unix_ms: Option<u64>,
}
impl EndpointView {
    fn terminal(&self) -> bool {
        !self.attempted
            || (!self.prepared && self.absent)
            || self.status.as_ref().is_some_and(Snapshot::finished)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct View {
    pub stream: Stream,
    #[serde(default)]
    pub management: Management,
    #[serde(default)]
    pub telemetry_json_bytes: u64,
    #[serde(default)]
    pub evidence_json_bytes: u64,
    pub controller_id: Uuid,
    pub state: String,
    pub updated_unix_ms: u64,
    pub run_id: Option<Uuid>,
    pub endpoints: Vec<EndpointView>,
    pub expected_receivers: usize,
    pub ready_receivers: usize,
    pub delivery: String,
    pub timing: String,
    pub overall: String,
    pub message: String,
    pub rounds: u64,
    pub report: Option<PathBuf>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Round {
    pub schema_version: u32,
    pub controller_id: Uuid,
    pub session: Session,
    pub config: Config,
    pub round_digest: String,
}
impl Round {
    fn new(controller_id: Uuid, config: Config) -> Result<Self> {
        let session = Session::from_sender(&config.profile(&config.sender, Role::Sender, None));
        let round_digest = agent::digest(&(controller_id, &session, &config))?;
        Ok(Self {
            schema_version: 1,
            controller_id,
            session,
            config,
            round_digest,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    Start,
    TogglePause,
    Stop,
    Reset,
    Shutdown,
    Configure {
        stream: Stream,
    },
    ConfigureManagement {
        management: Management,
    },
    ConfigureEndpoints {
        sender: Endpoint,
        receivers: Vec<Endpoint>,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Control {
    pub id: Uuid,
    pub action: Action,
}

pub fn submit(root: &Path, action: Action) -> Result<Uuid> {
    ensure!(
        root.join("identity.json").exists() && root.join("commands").is_dir(),
        "Not a controller state directory"
    );
    if let Ok(lock) = ProcessLock::acquire(&root.join("worker.lock")) {
        drop(lock);
        bail!("Controller worker is not running; reopen --controller CONFIG");
    }
    let id = Uuid::new_v4();
    let command = Control { id, action };
    let path = root
        .join("commands")
        .join(format!("{:020}-{id}.json", engine::now_ms()));
    engine::write_json(&path, &command)?;
    Ok(id)
}

pub fn ensure_worker(config_path: &Path) -> Result<PathBuf> {
    let config_path = fs::canonicalize(config_path)?;
    let config: Config = engine::read_json(&config_path)?;
    config.validate()?;
    fs::create_dir_all(&config.state_dir)?;
    let root = fs::canonicalize(&config.state_dir)?;
    let _init = ProcessLock::acquire(&root.join("init.lock"))?;
    if root.join("config.json").exists() {
        let saved: Config = engine::read_json(&root.join("config.json"))?;
        ensure!(
            saved == config,
            "Controller configuration changed outside Setup; use a new state_dir for another registry"
        );
    } else {
        engine::write_json(&root.join("config.json"), &config)?;
        engine::write_json(&root.join("source.json"), &config_path)?;
        engine::write_json(&root.join("identity.json"), &Uuid::new_v4())?;
    }
    for dir in ["commands", "processed", "rounds", "agents"] {
        fs::create_dir_all(root.join(dir))?;
    }
    if let Ok(lock) = ProcessLock::acquire(&root.join("worker.lock")) {
        drop(lock);
        let log = File::options()
            .append(true)
            .create(true)
            .open(root.join("controller.log"))?;
        let mut cmd = Command::new(std::env::current_exe()?);
        cmd.arg("--controller-worker")
            .arg(&root)
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log);
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
        let mut child = cmd.spawn()?;
        thread::spawn(move || {
            let _ = child.wait();
        });
    }
    Ok(root)
}

struct Runtime {
    root: PathBuf,
    config: Config,
    view: View,
    clients: Vec<Option<Client>>,
    reconnect: Vec<Option<Instant>>,
    round: Option<Round>,
    deadline: Option<Instant>,
    pending_reset: bool,
    shutdown: bool,
    pause: bool,
    abort_reason: Option<String>,
    polled: Vec<Option<Instant>>,
    poll_cursor: usize,
    telemetry_pacer: Pacer,
}

impl Runtime {
    fn event(&self, name: &str, detail: serde_json::Value) -> Result<()> {
        if let Some(run) = self.view.run_id {
            let mut file = File::options().append(true).create(true).open(
                self.root
                    .join("rounds")
                    .join(run.to_string())
                    .join("events.jsonl"),
            )?;
            serde_json::to_writer(
                &mut file,
                &serde_json::json!({"event":name,"time_unix_ms":engine::now_ms(),"run_id":run,"detail":detail}),
            )?;
            file.write_all(b"\n")?;
        }
        Ok(())
    }
    fn publish(&mut self) -> Result<()> {
        self.view.updated_unix_ms = engine::now_ms();
        self.view.ready_receivers = self
            .view
            .endpoints
            .iter()
            .skip(1)
            .filter(|e| e.ready)
            .count();
        engine::write_json(&self.root.join("snapshot.json"), &self.view)
    }
    fn rpc(&mut self, i: usize, op: Operation) -> Result<Reply> {
        let result = self.clients[i]
            .as_mut()
            .context("Endpoint is disconnected")?
            .call(self.view.controller_id, op);
        if result.is_ok() {
            self.view.endpoints[i].last_contact_unix_ms = Some(engine::now_ms());
        }
        if self.clients[i].as_ref().is_some_and(|c| c.broken) {
            self.clients[i] = None;
            self.view.endpoints[i].connected = false;
        }
        result
    }
    fn connect(&mut self, i: usize) -> Result<()> {
        if self.clients[i].is_some() && self.view.endpoints[i].connected {
            return Ok(());
        }
        self.clients[i] = None;
        ensure!(
            self.reconnect[i].is_none_or(|t| t.elapsed() >= Duration::from_secs(1)),
            "Reconnecting endpoint"
        );
        self.reconnect[i] = Some(Instant::now());
        let endpoint = self.config.endpoints()[i].clone();
        let role = self.view.endpoints[i].role;
        let client = Client::connect(
            &endpoint,
            role,
            &self.root.join("agents"),
            Duration::from_millis(self.config.rpc_timeout_ms),
            self.config.management.ssh_dscp,
        )?;
        self.clients[i] = Some(client);
        let reply = self.rpc(i, Operation::Hello)?;
        let Reply::Info(info) = reply else {
            bail!("Invalid registration reply");
        };
        ensure!(
            info.protocol == agent::PROTOCOL && info.role == role,
            "Agent role/protocol mismatch"
        );
        ensure!(
            info.interfaces
                .contains(&(endpoint.interface, endpoint.source)),
            "Configured interface/address is absent at {}",
            endpoint.id
        );
        self.view.endpoints[i].info = Some(info);
        self.view.endpoints[i].connected = true;
        Ok(())
    }
    fn start(&mut self) -> Result<()> {
        ensure!(
            ["IDLE", "COMPLETE", "ERROR"].contains(&self.view.state.as_str()),
            "A run is already active; use reset"
        );
        ensure!(
            self.view.endpoints.iter().all(EndpointView::terminal),
            "Unfinished endpoints must be stopped before a new run"
        );
        self.config.validate()?;
        let round = Round::new(self.view.controller_id, self.config.clone())?;
        let run = round.session.run_id;
        let dir = self.root.join("rounds").join(run.to_string());
        fs::create_dir(&dir)?;
        engine::write_json(&dir.join("manifest.json"), &round)?;
        self.view.run_id = Some(run);
        self.view.stream = self.config.stream.clone();
        self.view.state = "PREPARING".into();
        self.view.delivery = "PENDING".into();
        self.view.overall = "INCONCLUSIVE".into();
        self.view.report = None;
        self.view.message =
            "Preparing all endpoints; sender is gated until every receiver is ready".into();
        self.pause = false;
        self.abort_reason = None;
        for e in &mut self.view.endpoints {
            e.status = None;
            e.error = None;
            e.ready = false;
            e.attempted = false;
            e.prepared = false;
            e.absent = false;
            e.polled_unix_ms = None;
        }
        self.reconnect.fill(None);
        self.polled.fill(None);
        self.telemetry_pacer = Pacer::default();
        self.view.management = self.config.management.clone();
        self.view.telemetry_json_bytes = 0;
        self.view.evidence_json_bytes = 0;
        self.round = Some(round.clone());
        self.event("PREPARE", serde_json::json!({"receivers":self.config.receivers.iter().map(|e|&e.id).collect::<Vec<_>>(),"digest":round.round_digest}))?;
        self.deadline =
            Some(Instant::now() + Duration::from_millis(self.config.readiness_timeout_ms));
        self.publish()?;
        for i in 0..self.view.endpoints.len() {
            let prepared = (|| -> Result<()> {
                self.connect(i)?;
                let endpoint = self.config.endpoints()[i];
                let profile = self.config.profile(
                    endpoint,
                    self.view.endpoints[i].role,
                    Some(round.session.clone()),
                );
                self.view.endpoints[i].attempted = true;
                match self.rpc(
                    i,
                    Operation::Prepare {
                        profile,
                        round_digest: round.round_digest.clone(),
                    },
                )? {
                    Reply::Ack | Reply::Status(_) => {
                        self.view.endpoints[i].prepared = true;
                        Ok(())
                    }
                    _ => bail!("Invalid prepare acknowledgement"),
                }
            })();
            if let Err(e) = prepared {
                self.view.endpoints[i].error = Some(format!("{e:#}"));
                self.stop(Some(format!(
                    "{} could not prepare",
                    self.view.endpoints[i].id
                )));
                break;
            }
            self.publish()?;
        }
        Ok(())
    }
    fn stop(&mut self, reason: Option<String>) {
        self.abort_reason = Some(reason.unwrap_or_else(|| "Operator stop".into()));
        self.view.state = "STOPPING".into();
        self.view.message = self.abort_reason.clone().unwrap();
        self.deadline =
            Some(Instant::now() + Duration::from_millis(self.config.readiness_timeout_ms));
    }
    fn action(&mut self, action: Action) -> Result<()> {
        match action {
            Action::Start => self.start()?,
            Action::TogglePause => {
                ensure!(
                    ["RUNNING", "PAUSED", "PAUSING", "RESUMING"]
                        .contains(&self.view.state.as_str()),
                    "Wait for the run to start before pausing"
                );
                let run = self.view.run_id.context("No run")?;
                self.pause = !self.pause;
                self.rpc(
                    0,
                    if self.pause {
                        Operation::Pause { run }
                    } else {
                        Operation::Resume { run }
                    },
                )?;
                self.view.state = if self.pause { "PAUSING" } else { "RESUMING" }.into();
                self.event(
                    if self.pause {
                        "PAUSE_REQUEST"
                    } else {
                        "RESUME_REQUEST"
                    },
                    serde_json::json!({}),
                )?;
                self.view.message =
                    "Sender pause/resume requested; receivers continue listening".into();
            }
            Action::Stop => {
                if self.round.is_some() && !["COMPLETE", "IDLE"].contains(&self.view.state.as_str())
                {
                    self.pending_reset = false;
                    self.stop(None);
                }
            }
            Action::Reset => {
                if ["IDLE", "COMPLETE", "ERROR"].contains(&self.view.state.as_str())
                    && self.view.endpoints.iter().all(EndpointView::terminal)
                {
                    self.start()?;
                } else {
                    self.pending_reset = true;
                    self.stop(Some(
                        "Reset: saving previous evidence before restarting".into(),
                    ));
                }
            }
            Action::Shutdown => {
                self.shutdown = true;
                self.pending_reset = false;
                if self.round.is_some()
                    && !["COMPLETE", "IDLE", "ERROR"].contains(&self.view.state.as_str())
                {
                    self.stop(Some("Controller shutdown".into()));
                }
            }
            Action::ConfigureEndpoints { sender, receivers } => {
                ensure!(
                    ["IDLE", "COMPLETE"].contains(&self.view.state.as_str())
                        && self.view.endpoints.iter().all(EndpointView::terminal),
                    "Finish the run before changing endpoints"
                );
                let mut next = self.config.clone();
                next.sender = sender;
                next.receivers = receivers;
                next.validate()?;
                crate::console::validate_config(&self.root, &next)?;
                // Retain the prior registry and its report link before clearing Live.
                let archive = self.root.join("registries");
                fs::create_dir_all(&archive)?;
                engine::write_json(
                    &archive.join(format!("{}.json", Uuid::new_v4())),
                    &serde_json::json!({"config":self.config,"run":self.view.run_id,"report":self.view.report}),
                )?;
                let source: PathBuf = engine::read_json(&self.root.join("source.json"))?;
                engine::write_json(&source, &next)?;
                engine::write_json(&self.root.join("config.json"), &next)?;
                self.clients.clear();
                self.config = next;
                let count = self.config.receivers.len() + 1;
                self.clients = (0..count).map(|_| None).collect();
                self.reconnect = vec![None; count];
                self.polled = vec![None; count];
                self.poll_cursor = 0;
                self.round = None;
                self.deadline = None;
                self.abort_reason = None;
                self.pending_reset = false;
                self.view.endpoints = endpoint_views(&self.config);
                self.view.expected_receivers = self.config.receivers.len();
                self.view.ready_receivers = 0;
                self.view.run_id = None;
                self.view.report = None;
                self.view.state = "IDLE".into();
                self.view.delivery = "PENDING".into();
                self.view.overall = "INCONCLUSIVE".into();
                self.view.message =
                    "Endpoint registry saved; previous results retained under rounds/".into();
            }
            Action::ConfigureManagement { management } => {
                ensure!(
                    ["IDLE", "COMPLETE"].contains(&self.view.state.as_str()),
                    "Settings are frozen during a run"
                );
                let mut next = self.config.clone();
                next.management = management;
                next.validate()?;
                crate::console::validate_config(&self.root, &next)?;
                let source: PathBuf = engine::read_json(&self.root.join("source.json"))?;
                engine::write_json(&source, &next)?;
                engine::write_json(&self.root.join("config.json"), &next)?;
                self.config = next;
                // Reconnect with the newly requested SSH marking before next run.
                self.clients.iter_mut().for_each(|c| *c = None);
                for e in &mut self.view.endpoints {
                    e.connected = false;
                }
                self.reconnect.fill(None);
                self.view.message = "Management settings saved for the next run".into();
            }
            Action::Configure { stream } => {
                ensure!(
                    ["IDLE", "COMPLETE"].contains(&self.view.state.as_str()),
                    "Settings are frozen during a run"
                );
                let mut next = self.config.clone();
                next.stream = stream;
                next.validate()?;
                crate::console::validate_config(&self.root, &next)?;
                let source: PathBuf = engine::read_json(&self.root.join("source.json"))?;
                engine::write_json(&source, &next)?;
                engine::write_json(&self.root.join("config.json"), &next)?;
                self.config = next;
                self.view.message = "Settings saved for the next run".into();
            }
        }
        Ok(())
    }
    fn poll(&mut self) -> Result<()> {
        if ["IDLE", "COMPLETE"].contains(&self.view.state.as_str()) {
            for i in 0..self.view.endpoints.len() {
                if !self.view.endpoints[i].connected
                    && self.reconnect[i].is_none_or(|t| t.elapsed() >= Duration::from_secs(5))
                {
                    match self.connect(i) {
                        Ok(()) => self.view.endpoints[i].error = None,
                        Err(e) => self.view.endpoints[i].error = Some(format!("{e:#}")),
                    }
                    self.publish()?;
                } else if self.view.endpoints[i].connected
                    && self.reconnect[i].is_none_or(|t| t.elapsed() >= Duration::from_secs(5))
                {
                    self.reconnect[i] = Some(Instant::now());
                    match self.rpc(i, Operation::Hello) {
                        Ok(Reply::Info(info))
                            if info.protocol == agent::PROTOCOL
                                && info.role == self.view.endpoints[i].role =>
                        {
                            self.view.endpoints[i].info = Some(info);
                            self.view.endpoints[i].error = None;
                        }
                        reply => {
                            self.view.endpoints[i].error = Some(match reply {
                                Err(e) => format!("{e:#}"),
                                _ => "Invalid endpoint heartbeat".into(),
                            });
                            self.view.endpoints[i].connected = false;
                            self.clients[i] = None;
                        }
                    }
                    self.publish()?;
                }
            }
            return Ok(());
        }
        if ["ERROR", "SHUTDOWN"].contains(&self.view.state.as_str()) {
            return Ok(());
        }
        let round = self.round.clone().context("Active state has no manifest")?;
        let run = round.session.run_id;
        let routine = ["RUNNING", "PAUSED"].contains(&self.view.state.as_str());
        let count = self.view.endpoints.len();
        let cursor = self.poll_cursor;
        for step in 0..count {
            let i = (cursor + step) % count;
            if !self.view.endpoints[i].attempted {
                continue;
            }
            if routine
                && (!self.telemetry_pacer.ready(Instant::now())
                    || self.polled[i].is_some_and(|t| {
                        t.elapsed() < Duration::from_millis(self.config.management.poll_ms)
                    }))
            {
                continue;
            }
            let result = (|| -> Result<()> {
                self.connect(i)?;
                self.polled[i] = Some(Instant::now());
                self.view.endpoints[i].polled_unix_ms = Some(engine::now_ms());
                let reply = self.rpc(i, Operation::Status { run });
                if let Some(client) = &self.clients[i] {
                    let bytes = client.exchange_bytes;
                    if routine {
                        self.view.telemetry_json_bytes += bytes as u64;
                        self.telemetry_pacer.charge(
                            Instant::now(),
                            bytes,
                            self.config.management.telemetry_bytes_per_sec,
                        );
                    }
                }
                self.poll_cursor = (i + 1) % count;
                match reply? {
                    Reply::Status(status) => {
                        let Status {
                            snapshot,
                            round_digest,
                            fresh,
                            ..
                        } = *status;
                        ensure!(
                            round_digest == round.round_digest
                                && snapshot.run_id == run
                                && snapshot.role == self.view.endpoints[i].role
                                && snapshot.expected_packets == round.session.packets,
                            "Endpoint status does not match the frozen manifest"
                        );
                        self.view.endpoints[i].ready =
                            fresh && snapshot.state == if i == 0 { "ARMED" } else { "LISTENING" };
                        let failed = snapshot.state == "ERROR";
                        self.view.endpoints[i].status = Some(snapshot);
                        ensure!(fresh, "Endpoint heartbeat is stale");
                        ensure!(
                            !failed,
                            "Endpoint measurement failed; inspect its saved evidence"
                        );
                        self.view.endpoints[i].error = None;
                    }
                    Reply::Absent => {
                        self.view.endpoints[i].absent = true;
                        ensure!(
                            !self.view.endpoints[i].prepared,
                            "Prepared run disappeared from endpoint"
                        );
                    }
                    _ => bail!("Invalid status response"),
                }
                Ok(())
            })();
            if let Err(e) = result {
                self.view.endpoints[i].ready = false;
                self.view.endpoints[i].error = Some(format!("{e:#}"));
            }
            self.publish()?;
        }
        match self.view.state.as_str() {
            "PREPARING" => {
                if self
                    .view
                    .endpoints
                    .iter()
                    .all(|e| e.ready && e.error.is_none())
                {
                    self.event("READINESS_BARRIER_PASSED", serde_json::json!({"receivers":self.view.endpoints.iter().skip(1).map(|e|&e.id).collect::<Vec<_>>()}))?;
                    self.view.state = "RUNNING".into();
                    self.view.message = "All receivers joined; starting sender".into();
                    self.publish()?; // Persist intent before the idempotent GO request.
                    match self.rpc(0, Operation::Start { run }) {
                        Err(e) => self.stop(Some(format!("Sender start failed: {e:#}"))),
                        Ok(_) => self.event("SENDER_GO_ACK", serde_json::json!({}))?,
                    }
                } else if self.deadline.is_some_and(|d| Instant::now() >= d) {
                    self.stop(Some(
                        "Readiness barrier timed out; sender was not released".into(),
                    ));
                }
            }
            "RUNNING" | "PAUSED" | "PAUSING" | "RESUMING" => {
                if self.view.endpoints.iter().any(|e| e.error.is_some()) {
                    self.stop(Some(
                        "Endpoint unavailable; stopping and preserving evidence".into(),
                    ));
                } else if let Some(sender) = &self.view.endpoints[0].status {
                    if sender.finished() {
                        if sender.state == "FINALIZED"
                            && sender.sent == round.session.packets
                            && sender.errors.is_empty()
                        {
                            self.view.state = "FINALIZING".into();
                            self.view.message =
                                "Sender finished; draining and finalizing every receiver".into();
                            self.deadline = Some(
                                Instant::now()
                                    + Duration::from_millis(
                                        self.config.readiness_timeout_ms + round.session.drain_ms,
                                    ),
                            );
                        } else {
                            self.stop(Some("Sender did not complete the requested stream".into()));
                        }
                    } else if sender.state == "PAUSED" && self.pause {
                        self.view.state = "PAUSED".into();
                    } else if sender.state == "RUNNING" && !self.pause {
                        self.view.state = "RUNNING".into();
                    }
                }
            }
            "STOPPING" | "FINALIZING" => {
                let stopping = self.view.state == "STOPPING";
                for i in 0..self.view.endpoints.len() {
                    if !self.view.endpoints[i].attempted || self.view.endpoints[i].terminal() {
                        continue;
                    }
                    if !stopping && i == 0 {
                        continue;
                    }
                    if let Err(e) = self.rpc(
                        i,
                        if stopping {
                            Operation::Stop { run }
                        } else {
                            Operation::Finalize { run }
                        },
                    ) {
                        self.view.endpoints[i].error = Some(format!("{e:#}"));
                    }
                }
                if self.view.endpoints.iter().all(EndpointView::terminal)
                    || self.deadline.is_some_and(|d| Instant::now() >= d)
                {
                    let all_terminal = self.view.endpoints.iter().all(EndpointView::terminal);
                    self.collect()?;
                    if self.pending_reset {
                        self.pending_reset = false;
                        if all_terminal {
                            self.start()?;
                        } else {
                            self.view.message =
                                "Reset blocked: an endpoint has not confirmed shutdown".into();
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn collect(&mut self) -> Result<()> {
        let round = self.round.clone().context("Missing round")?;
        let run = round.session.run_id;
        let dir = self.root.join("rounds").join(run.to_string());
        self.view.message = "Collecting complete endpoint evidence".into();
        self.publish()?;
        let mut evidence_pacer = Pacer::default();
        let mut reports = Vec::new();
        let mut evidence_errors = Vec::new();
        for i in 0..self.view.endpoints.len() {
            let id = self.view.endpoints[i].id.clone();
            if !self.view.endpoints[i]
                .status
                .as_ref()
                .is_some_and(Snapshot::finished)
            {
                evidence_errors.push(format!("{id}: final evidence unavailable"));
                continue;
            }
            let collected = (|| -> Result<Snapshot> {
                let mut bytes = Vec::new();
                let mut hash = None;
                let mut size = None;
                loop {
                    while !evidence_pacer.ready(Instant::now()) {
                        self.publish()?;
                        thread::sleep(Duration::from_millis(50));
                    }
                    let Reply::Chunk {
                        offset,
                        total,
                        sha256,
                        data,
                    } = self.rpc(
                        i,
                        Operation::Evidence {
                            run,
                            offset: bytes.len(),
                        },
                    )?
                    else {
                        bail!("Invalid evidence reply");
                    };
                    let cost = self.clients[i].as_ref().map_or(0, |c| c.exchange_bytes);
                    self.view.evidence_json_bytes += cost as u64;
                    self.event("EVIDENCE_CHUNK", serde_json::json!({"endpoint":id,"offset":offset,"total":total,"json_bytes":cost}))?;
                    evidence_pacer.charge(
                        Instant::now(),
                        cost,
                        self.config.management.evidence_bytes_per_sec,
                    );
                    ensure!(
                        offset == bytes.len() && total <= 512 * 1024 * 1024 && !data.is_empty(),
                        "Invalid evidence chunk"
                    );
                    ensure!(
                        hash.as_ref().is_none_or(|h| h == &sha256)
                            && size.is_none_or(|s| s == total),
                        "Evidence changed during transfer"
                    );
                    hash = Some(sha256);
                    size = Some(total);
                    bytes.extend_from_slice(data.as_bytes());
                    self.view.message = format!("Collecting {id}: {} / {total} bytes", bytes.len());
                    self.publish()?;
                    ensure!(bytes.len() <= total, "Evidence exceeds declared length");
                    if bytes.len() == total {
                        break;
                    }
                }
                ensure!(
                    Some(format!("{:x}", Sha256::digest(&bytes))) == hash,
                    "Evidence checksum mismatch"
                );
                let report: Snapshot = serde_json::from_slice(&bytes)?;
                validate_evidence(&report, &round, self.view.endpoints[i].role)?;
                fs::write(dir.join(format!("{id}.result.json")), &bytes)?;
                engine::write_json(&dir.join(format!("{id}.checksum.json")), &hash)?;
                Ok(report)
            })();
            match collected {
                Ok(mut report) => {
                    // The complete, verified artifact is already saved above.
                    // Keep dashboard/aggregate memory bounded across receivers.
                    report.missing_ranges.truncate(64);
                    self.view.endpoints[i].status = Some(report.clone());
                    reports.push((id, report));
                }
                Err(e) => evidence_errors.push(format!("{id}: {e:#}")),
            }
        }
        let observed_failure = reports.iter().any(|(_, s)| {
            s.state == "ERROR"
                || !s.errors.is_empty()
                || s.delivery == "FAIL"
                || (s.role == Role::Sender
                    && s.state == "FINALIZED"
                    && s.sent != round.session.packets)
        });
        let complete = reports.len() == self.view.endpoints.len()
            && evidence_errors.is_empty()
            && reports.iter().all(|(_, s)| s.state == "FINALIZED")
            && reports.iter().all(|(_, s)| {
                if s.role == Role::Sender {
                    s.sent == round.session.packets
                } else {
                    s.counters.unique == round.session.packets && s.missing_ranges.is_empty()
                }
            });
        self.view.delivery = if observed_failure {
            "FAIL"
        } else if self.abort_reason.is_some() {
            "ABORTED"
        } else if complete {
            "COMPLETE"
        } else {
            "INCONCLUSIVE"
        }
        .into();
        self.view.overall = if observed_failure {
            "FAIL"
        } else if self.abort_reason.is_some() {
            "ABORTED"
        } else {
            "INCONCLUSIVE"
        }
        .into();
        self.view.state = if self.view.endpoints.iter().all(EndpointView::terminal) {
            "COMPLETE"
        } else {
            "ERROR"
        }
        .into();
        self.view.message = if evidence_errors.is_empty() {
            "Run saved. Start or Reset prepares a fresh shared session automatically.".into()
        } else {
            format!("Evidence incomplete: {}", evidence_errors.join("; "))
        };
        self.view.rounds += 1;
        self.view.report = Some(dir.join("summary.json"));
        let summary = serde_json::json!({"schema_version":1,"manifest":round,"status":self.view,"evidence_errors":evidence_errors,
            "abort_reason":self.abort_reason,"reports":reports.iter().map(|(id,_)|id).collect::<Vec<_>>()});
        engine::write_json(&dir.join("summary.json"), &summary)?;
        self.event(
            "FINALIZED",
            serde_json::json!({"delivery":self.view.delivery,"overall":self.view.overall}),
        )?;
        Ok(())
    }
}

pub fn validate_evidence(s: &Snapshot, round: &Round, role: Role) -> Result<()> {
    ensure!(
        s.run_id == round.session.run_id
            && s.role == role
            && s.expected_packets == round.session.packets
            && s.finished(),
        "Evidence identity/count/state mismatch"
    );
    ensure!(
        s.counters.unique <= s.expected_packets,
        "Unique count exceeds expected range"
    );
    if role == Role::Receiver {
        let mut previous = 0;
        let mut missing = 0;
        for &[first, last] in &s.missing_ranges {
            ensure!(
                first > previous && first >= 1 && first <= last && last <= s.expected_packets,
                "Invalid/overlapping missing sequence ranges"
            );
            missing += last - first + 1;
            previous = last;
        }
        if s.state != "ERROR" {
            ensure!(
                missing == s.expected_packets - s.counters.unique,
                "Missing range count disagrees with unique count"
            );
        }
    }
    Ok(())
}

fn endpoint_views(config: &Config) -> Vec<EndpointView> {
    config
        .endpoints()
        .iter()
        .enumerate()
        .map(|(i, e)| EndpointView {
            id: e.id.clone(),
            role: if i == 0 { Role::Sender } else { Role::Receiver },
            connected: false,
            ready: false,
            info: None,
            status: None,
            error: None,
            attempted: false,
            prepared: false,
            absent: false,
            polled_unix_ms: None,
            last_contact_unix_ms: None,
        })
        .collect()
}

pub fn run(root: &Path) -> Result<()> {
    let _lock = ProcessLock::acquire(&root.join("worker.lock"))?;
    engine::write_json(&root.join("worker.pid.json"), &std::process::id())?;
    let config: Config = engine::read_json(&root.join("config.json"))?;
    config.validate()?;
    let controller_id: Uuid = engine::read_json(&root.join("identity.json"))?;
    let old: Option<View> = engine::read_json(&root.join("snapshot.json")).ok();
    let endpoints = endpoint_views(&config);
    let view = old.clone().unwrap_or(View {
        stream: config.stream.clone(),
        management: config.management.clone(),
        telemetry_json_bytes: 0,
        evidence_json_bytes: 0,
        controller_id,
        state: "IDLE".into(),
        updated_unix_ms: engine::now_ms(),
        run_id: None,
        endpoints,
        expected_receivers: config.receivers.len(),
        ready_receivers: 0,
        delivery: "PENDING".into(),
        timing: "UNQUALIFIED".into(),
        overall: "INCONCLUSIVE".into(),
        message: "Start prepares a new shared session and waits for every receiver".into(),
        rounds: 0,
        report: None,
    });
    let count = config.receivers.len() + 1;
    let mut runtime = Runtime {
        root: root.into(),
        config,
        view,
        clients: (0..count).map(|_| None).collect(),
        reconnect: vec![None; count],
        round: None,
        deadline: None,
        pending_reset: false,
        shutdown: false,
        pause: false,
        abort_reason: None,
        polled: vec![None; count],
        poll_cursor: 0,
        telemetry_pacer: Pacer::default(),
    };
    if let Some(run) = runtime.view.run_id {
        runtime.round = Some(engine::read_json(
            &root
                .join("rounds")
                .join(run.to_string())
                .join("manifest.json"),
        )?);
        if !["IDLE", "COMPLETE", "ERROR", "SHUTDOWN"].contains(&runtime.view.state.as_str()) {
            runtime.stop(Some(
                "Controller recovery: stopping interrupted run and retaining evidence".into(),
            ));
        }
    }
    if runtime.view.state == "SHUTDOWN" {
        runtime.view.state = if runtime.view.run_id.is_some() {
            "COMPLETE"
        } else {
            "IDLE"
        }
        .into();
    }
    runtime.publish()?;
    for i in 0..count {
        if let Err(e) = runtime.connect(i) {
            runtime.view.endpoints[i].error = Some(format!("{e:#}"));
        }
        runtime.publish()?;
    }
    loop {
        let mut commands = fs::read_dir(root.join("commands"))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|s| s == "json"))
            .collect::<Vec<_>>();
        commands.sort();
        if !commands.is_empty() {
            for path in commands {
                let command: Control = engine::read_json(&path)?;
                let receipt = root.join("processed").join(format!("{}.json", command.id));
                if !receipt.exists() {
                    let result = runtime
                        .action(command.action.clone())
                        .map_err(|e| format!("{e:#}"));
                    if let Err(e) = &result {
                        runtime.view.message = e.clone();
                    }
                    engine::write_json(
                        &receipt,
                        &serde_json::json!({"command":command,"result":result}),
                    )?;
                }
                fs::remove_file(path)?;
            }
            runtime.publish()?;
            continue; // Process any controls queued during preparation before GO.
        }
        if let Err(e) = runtime.poll() {
            runtime.stop(Some(format!("Controller error: {e:#}")));
        }
        runtime.publish()?;
        if runtime.shutdown && ["IDLE", "COMPLETE", "ERROR"].contains(&runtime.view.state.as_str())
        {
            runtime.view.state = "SHUTDOWN".into();
            runtime.publish()?;
            break;
        }
        thread::sleep(Duration::from_millis(150));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config() -> Config {
        Config {
            schema_version: 1,
            state_dir: "controller-test".into(),
            sender: Endpoint {
                id: "tx".into(),
                interface: "eth0".into(),
                source: Ipv4Addr::new(192, 0, 2, 1),
                transport: Transport::Local {
                    root: "tx-agent".into(),
                },
            },
            receivers: vec![Endpoint {
                id: "rx".into(),
                interface: "eth0".into(),
                source: Ipv4Addr::new(192, 0, 2, 2),
                transport: Transport::Local {
                    root: "rx-agent".into(),
                },
            }],
            stream: Stream {
                group: Ipv4Addr::new(239, 1, 1, 1),
                port: 5000,
                ttl: 1,
                payload_bytes: 256,
                pps: 100,
                packets: 7,
                drain_ms: 500,
                dscp: 0,
            },
            rpc_timeout_ms: 1000,
            readiness_timeout_ms: 5000,
            management: Management::default(),
        }
    }
    #[test]
    fn pacing_is_aggregate_and_does_not_accumulate_idle_burst_credit() {
        let now = Instant::now();
        let mut p = Pacer::default();
        assert!(p.ready(now));
        p.charge(now, 2048, 1024);
        assert!(!p.ready(now + Duration::from_millis(1999)));
        assert!(p.ready(now + Duration::from_secs(2)));
        // Another endpoint shares the same debt, not its own full rate.
        p.charge(now, 1024, 1024);
        assert!(!p.ready(now + Duration::from_millis(2999)));
        let later = now + Duration::from_secs(60);
        p.charge(later, 1024, 1024);
        assert!(!p.ready(later + Duration::from_millis(999)));
    }
    #[test]
    fn management_defaults_and_invalid_rates_and_dscp() {
        let c = config();
        let mut json = serde_json::to_value(&c).unwrap();
        json.as_object_mut().unwrap().remove("management");
        json["stream"].as_object_mut().unwrap().remove("dscp");
        let old: Config = serde_json::from_value(json).unwrap();
        assert_eq!(old.management, Management::default());
        assert_eq!(old.stream.dscp, 0);
        for (poll, telemetry, evidence, dscp) in [
            (0, 1024, 1024, None),
            (1000, 0, 1024, None),
            (1000, 1024, 0, None),
            (1000, 1024, 1024, Some(64)),
        ] {
            let mut invalid = c.clone();
            invalid.management = Management {
                poll_ms: poll,
                telemetry_bytes_per_sec: telemetry,
                evidence_bytes_per_sec: evidence,
                ssh_dscp: dscp,
            };
            assert!(invalid.validate().is_err());
        }
        let mut invalid = c;
        invalid.stream.dscp = 64;
        assert!(invalid.validate().is_err());
    }
    #[test]
    fn multicast_dscp_is_part_of_the_shared_session() {
        let mut c = config();
        c.stream.dscp = 34;
        let round = Round::new(Uuid::new_v4(), c).unwrap();
        assert_eq!(round.session.dscp, 34);
        let mut rx = round.config.profile(
            &round.config.receivers[0],
            Role::Receiver,
            Some(round.session),
        );
        assert!(rx.validate().is_ok());
        rx.dscp = 0;
        assert!(rx.validate().is_err());
    }
    #[test]
    fn registry_rejects_duplicate_identity_and_unsafe_transport_arguments() {
        let c = config();
        assert!(c.validate().is_ok());
        let mut duplicate = c.clone();
        duplicate.receivers[0].id = "tx".into();
        assert!(duplicate.validate().is_err());
        duplicate = c.clone();
        duplicate.receivers[0].transport = duplicate.sender.transport.clone();
        assert!(duplicate.validate().is_err());
        let mut unsafe_host = c.clone();
        unsafe_host.sender.transport = Transport::Ssh {
            host: "-oProxyCommand=bad".into(),
            executable: "mcast-rs".into(),
            root: "agent".into(),
            container: None,
        };
        assert!(unsafe_host.validate().is_err());
        assert_eq!(quote("a'b"), "'a'\\''b'");
    }
    #[test]
    fn evidence_reconciliation_rejects_hidden_tail_loss_and_overlaps() {
        let round = Round::new(Uuid::new_v4(), config()).unwrap();
        let p = round.config.profile(
            &round.config.receivers[0],
            Role::Receiver,
            Some(round.session.clone()),
        );
        let mut s = Snapshot::initial(&crate::engine::Manifest {
            schema_version: 1,
            run_id: round.session.run_id,
            profile: p,
        });
        s.state = "FINALIZED".into();
        s.counters.unique = 5;
        s.missing_ranges = vec![[1, 1], [7, 7]];
        assert!(validate_evidence(&s, &round, Role::Receiver).is_ok());
        s.missing_ranges = vec![[1, 1]];
        assert!(validate_evidence(&s, &round, Role::Receiver).is_err());
        s.missing_ranges = vec![[1, 2], [2, 2]];
        assert!(validate_evidence(&s, &round, Role::Receiver).is_err());
        s.run_id = Uuid::new_v4();
        assert!(validate_evidence(&s, &round, Role::Receiver).is_err());
    }
}
