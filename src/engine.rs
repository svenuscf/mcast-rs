use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    fs,
    io::ErrorKind,
    net::{Ipv4Addr, SocketAddrV4, UdpSocket},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

use crate::{
    profile::{Profile, Role},
    protocol::{Header, STREAM_ID},
    tracker::{Counters, Tracker},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema_version: u32,
    pub run_id: Uuid,
    pub profile: Profile,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub run_id: Uuid,
    pub state: String,
    pub updated_unix_ms: u64,
    pub elapsed_secs: f64,
    pub sent: u64,
    pub counters: Counters,
    pub provisional_gaps: u64,
    pub malformed: u64,
    pub foreign: u64,
    pub max_send_lateness_us: u64,
    pub delivery: String,
    pub timing: String,
    pub overall: String,
    pub errors: Vec<String>,
    pub missing_ranges: Vec<[u64; 2]>,
    pub expected_packets: u64,
    pub expected_receivers: u32,
    pub scope: String,
    #[serde(default)]
    pub first_gap_sequence: Option<u64>,
    #[serde(default)]
    pub pause_count: u64,
    #[serde(default)]
    pub stop_reason: Option<String>,
    #[serde(default)]
    pub role: Role,
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

impl Snapshot {
    pub fn initial(m: &Manifest) -> Self {
        Self {
            run_id: m.run_id,
            state: "PREFLIGHT".into(),
            updated_unix_ms: now_ms(),
            elapsed_secs: 0.,
            sent: 0,
            counters: Counters::default(),
            provisional_gaps: 0,
            malformed: 0,
            foreign: 0,
            max_send_lateness_us: 0,
            delivery: "PENDING".into(),
            timing: "UNQUALIFIED".into(),
            overall: "INCONCLUSIVE".into(),
            errors: vec![],
            missing_ranges: vec![],
            expected_packets: m.profile.packets,
            expected_receivers: 1,
            scope: "Single-host multicast loopback; one ASM stream; no distributed timing evidence"
                .into(),
            first_gap_sequence: None,
            pause_count: 0,
            stop_reason: None,
            role: m.profile.role,
        }
    }
    pub fn finished(&self) -> bool {
        matches!(self.state.as_str(), "FINALIZED" | "ABORTED" | "ERROR")
    }
}

pub fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(value)?)
        .with_context(|| format!("Write {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("Publish {}", path.display()))?;
    Ok(())
}

pub fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T> {
    Ok(serde_json::from_slice(
        &fs::read(path).with_context(|| format!("Read {}", path.display()))?,
    )?)
}

struct Capture {
    tracker: Tracker,
    malformed: u64,
    foreign: u64,
    error: Option<String>,
}

fn sockets(p: &Profile) -> Result<(Option<UdpSocket>, Option<UdpSocket>)> {
    p.validate_host()?;
    let rx = if p.role != Role::Sender {
        let rx = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        // Deliberately exclusive: another prototype must not silently share this port.
        rx.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, p.port).into())
            .context("Bind receiver; select another port if it is already in use")?;
        rx.join_multicast_v4(&p.group, &p.source)
            .context("Join ASM group on selected interface")?;
        rx.set_read_timeout(Some(Duration::from_millis(50)))?;
        Some(rx.into())
    } else {
        None
    };
    let tx = if p.role != Role::Receiver {
        let tx = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        tx.bind(&SocketAddrV4::new(p.source, 0).into())?;
        tx.set_multicast_if_v4(&p.source)?;
        tx.set_multicast_ttl_v4(p.ttl)?;
        tx.set_tos_v4(u32::from(p.dscp) << 2)?;
        tx.set_multicast_loop_v4(p.role == Role::Local)?;
        tx.set_write_timeout(Some(Duration::from_millis(100)))?;
        Some(tx.into())
    } else {
        None
    };
    Ok((rx, tx))
}

pub fn run(dir: &Path) -> Result<Snapshot> {
    let mut dir = dir.to_path_buf();
    loop {
        let snapshot = run_once(&dir)?;
        if snapshot.stop_reason.as_deref() != Some("RESET") {
            return Ok(snapshot);
        }
        let old: Manifest = read_json(&dir.join("manifest.json"))?;
        let manifest = Manifest {
            run_id: Uuid::new_v4(),
            ..old
        };
        let next = dir
            .parent()
            .context("Run directory has no parent")?
            .join(manifest.run_id.to_string());
        fs::create_dir(&next)?;
        write_json(&next.join("manifest.json"), &manifest)?;
        write_json(&next.join("snapshot.json"), &Snapshot::initial(&manifest))?;
        let next = fs::canonicalize(next)?;
        write_json(&dir.join("next_run.json"), &next)?;
        dir = next;
    }
}

fn run_once(dir: &Path) -> Result<Snapshot> {
    let manifest: Manifest = read_json(&dir.join("manifest.json"))?;
    anyhow::ensure!(manifest.schema_version == 1, "Unsupported manifest version");
    if manifest.profile.role != Role::Local {
        anyhow::ensure!(
            manifest
                .profile
                .session
                .as_ref()
                .is_some_and(|s| s.run_id == manifest.run_id),
            "Manifest and shared session run IDs differ"
        );
    }
    let mut snapshot = Snapshot::initial(&manifest);
    snapshot.scope = match manifest.profile.role {
        Role::Local => snapshot.scope,
        Role::Sender => {
            "Standalone sender; remote receiver delivery is not observed; timing unqualified".into()
        }
        Role::Receiver => {
            "Standalone receiver; manually coordinated shared session; timing unqualified".into()
        }
    };
    if manifest.profile.coordinated {
        snapshot.scope = "Controller-coordinated run; socket membership readiness only; timing/forwarding qualification unavailable".into();
    }
    if manifest.profile.role == Role::Sender {
        snapshot.expected_receivers = 0;
    }
    write_json(&dir.join("snapshot.json"), &snapshot)?;
    let result = acquire(dir, &manifest, &mut snapshot);
    if let Err(e) = result {
        snapshot.state = "ERROR".into();
        snapshot.errors.push(format!("{e:#}"));
        snapshot.delivery = "INCONCLUSIVE".into();
        snapshot.overall = "INCONCLUSIVE".into();
    }
    snapshot.updated_unix_ms = now_ms();
    // Write the result before marking the live view final. No final pass exists
    // in this prototype, including when acquisition or persistence fails.
    write_json(&dir.join("result.json"), &snapshot)?;
    write_json(&dir.join("snapshot.json"), &snapshot)?;
    Ok(snapshot)
}

fn acquire(dir: &Path, m: &Manifest, view: &mut Snapshot) -> Result<()> {
    let (rx, tx) = sockets(&m.profile)?;
    let captured = Arc::new(Mutex::new(Capture {
        tracker: Tracker::new(m.profile.packets),
        malformed: 0,
        foreign: 0,
        error: None,
    }));
    let stop_rx = Arc::new(AtomicBool::new(false));
    let stop_tx = Arc::new(AtomicBool::new(false));
    let pause_tx = Arc::new(AtomicBool::new(false));
    let paused_ack = Arc::new(AtomicBool::new(false));
    let sent = Arc::new(AtomicU64::new(0));
    let lateness = Arc::new(AtomicU64::new(0));
    let (done_tx, done_rx) = mpsc::channel();
    let begin = Instant::now();
    let expected_source = if m.profile.role == Role::Local {
        m.profile.source
    } else {
        m.profile.session.as_ref().unwrap().sender_source
    };

    // Scoped threads are joined on every exit. Workers have bounded waits, so a
    // snapshot I/O failure can stop acquisition without orphaning packet loops.
    thread::scope(|scope| -> Result<()> {
        let rx_capture = captured.clone();
        let stop = stop_rx.clone();
        if let Some(rx) = rx {
            scope.spawn(move || {
                let mut buf = [0u8; 65_536];
                while !stop.load(Ordering::Relaxed) {
                    match rx.recv_from(&mut buf) {
                        Ok((n, source)) => {
                            let header = Header::decode(&buf[..n]);
                            let mut c = rx_capture.lock().unwrap();
                            match header {
                                None => c.malformed += 1,
                                Some(h)
                                    if h.run != m.run_id
                                        || h.stream != STREAM_ID
                                        || source.ip() != expected_source =>
                                {
                                    c.foreign += 1
                                }
                                Some(_) if n != m.profile.payload_bytes => c.malformed += 1,
                                Some(h) => c.tracker.observe(h.sequence),
                            }
                        }
                        Err(e)
                            if matches!(
                                e.kind(),
                                ErrorKind::WouldBlock
                                    | ErrorKind::TimedOut
                                    | ErrorKind::Interrupted
                            ) => {}
                        Err(e) => {
                            rx_capture.lock().unwrap().error = Some(e.to_string());
                            break;
                        }
                    }
                }
            });
        }
        let stop = stop_tx.clone();
        let sent_count = sent.clone();
        let late = lateness.clone();
        let pause = pause_tx.clone();
        let paused = paused_ack.clone();
        if let Some(tx) = tx {
            scope.spawn(move || {
                let mut payload = vec![0; m.profile.payload_bytes];
                let interval = Duration::from_secs_f64(1. / m.profile.pps as f64);
                let target = SocketAddrV4::new(m.profile.group, m.profile.port);
                let mut error = None;
                while m.profile.coordinated
                    && !dir.join("GO").exists()
                    && !stop.load(Ordering::Relaxed)
                {
                    thread::sleep(Duration::from_millis(5));
                }
                let mut next = Instant::now();
                for sequence in 1..=m.profile.packets {
                    // Shift the schedule after a late send; never catch up in bursts.
                    loop {
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        if pause.load(Ordering::Relaxed) {
                            paused.store(true, Ordering::Relaxed);
                            thread::sleep(Duration::from_millis(5));
                            // Resume on a new deadline; paused time is never debt.
                            next = Instant::now() + interval;
                            continue;
                        }
                        paused.store(false, Ordering::Relaxed);
                        if Instant::now() >= next {
                            break;
                        }
                        thread::sleep(
                            next.saturating_duration_since(Instant::now())
                                .min(Duration::from_millis(5)),
                        );
                    }
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let actual = Instant::now();
                    late.fetch_max(
                        actual.saturating_duration_since(next).as_micros() as u64,
                        Ordering::Relaxed,
                    );
                    Header {
                        run: m.run_id,
                        stream: STREAM_ID,
                        sequence,
                    }
                    .encode(&mut payload);
                    match tx.send_to(&payload, target) {
                        Ok(n) if n == payload.len() => {
                            sent_count.fetch_add(1, Ordering::Relaxed);
                        }
                        other => {
                            error = Some(format!("Send sequence {sequence}: {other:?}"));
                            break;
                        }
                    }
                    next = Instant::now() + interval;
                }
                let _ = done_tx.send(error);
            });
        }
        let monitored = (|| -> Result<()> {
            let mut drain_until = None;
            let mut was_paused = false;
            view.state = "RUNNING".into();
            loop {
                if dir.join("STOP").exists() || dir.join("RESET").exists() {
                    anyhow::ensure!(
                        !dir.join("RESET").exists() || m.profile.role == Role::Local,
                        "Network reset requires a fresh shared session distributed to receivers"
                    );
                    stop_tx.store(true, Ordering::Relaxed);
                    view.state = "ABORTED".into();
                    view.stop_reason = Some(
                        if dir.join("RESET").exists() {
                            "RESET"
                        } else {
                            "STOP"
                        }
                        .into(),
                    );
                    break;
                }
                if drain_until.is_none() {
                    if m.profile.role == Role::Receiver {
                        view.state = "LISTENING".into();
                        let complete =
                            captured.lock().unwrap().tracker.counters.unique == m.profile.packets;
                        if (!m.profile.coordinated && complete) || dir.join("FINISH").exists() {
                            view.stop_reason = Some(
                                if m.profile.coordinated {
                                    "CONTROLLER_FINALIZE"
                                } else if complete {
                                    "ALL_RECEIVED"
                                } else {
                                    "MANUAL_FINALIZE"
                                }
                                .into(),
                            );
                            drain_until =
                                Some(Instant::now() + Duration::from_millis(m.profile.drain_ms));
                            view.state = "DRAINING".into();
                        }
                    } else {
                        pause_tx.store(dir.join("PAUSE").exists(), Ordering::Relaxed);
                        let paused = paused_ack.load(Ordering::Relaxed);
                        if paused && !was_paused {
                            view.pause_count += 1;
                        }
                        was_paused = paused;
                        view.state = if m.profile.coordinated && !dir.join("GO").exists() {
                            "ARMED"
                        } else if paused {
                            "PAUSED"
                        } else {
                            "RUNNING"
                        }
                        .into();
                        match done_rx.try_recv() {
                            Ok(error) => {
                                if let Some(e) = error {
                                    view.errors.push(e);
                                }
                                drain_until = Some(
                                    Instant::now()
                                        + if m.profile.role == Role::Sender {
                                            Duration::ZERO
                                        } else {
                                            Duration::from_millis(m.profile.drain_ms)
                                        },
                                );
                                view.state = "DRAINING".into();
                            }
                            Err(mpsc::TryRecvError::Disconnected) => {
                                anyhow::bail!("Sender worker disconnected")
                            }
                            Err(mpsc::TryRecvError::Empty) => {}
                        }
                    }
                }
                update(view, &captured, &sent, &lateness, begin);
                write_json(&dir.join("snapshot.json"), view)?;
                if captured.lock().unwrap().error.is_some() {
                    anyhow::bail!("Receiver socket failed");
                }
                if drain_until.is_some_and(|d| Instant::now() >= d) {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
            Ok(())
        })();
        stop_tx.store(true, Ordering::Relaxed);
        stop_rx.store(true, Ordering::Relaxed);
        monitored
    })?;

    update(view, &captured, &sent, &lateness, begin);
    let capture = captured.lock().unwrap();
    if let Some(e) = &capture.error {
        view.errors.push(e.clone());
    }
    if m.profile.role != Role::Sender {
        view.missing_ranges = capture.tracker.missing_ranges();
    }
    if view.state == "ABORTED" {
        view.delivery = "ABORTED".into();
        view.overall = "ABORTED".into();
    } else {
        view.state = "FINALIZED".into();
        if m.profile.role == Role::Sender {
            view.delivery = "NOT_OBSERVED".into();
            view.overall = if view.errors.is_empty() {
                "INCONCLUSIVE"
            } else {
                "FAIL"
            }
            .into();
            return Ok(());
        }
        view.delivery = if view.counters.unique == m.profile.packets {
            "COMPLETE"
        } else {
            "FAIL"
        }
        .into();
        view.overall = if view.delivery == "FAIL" {
            "FAIL"
        } else {
            "INCONCLUSIVE"
        }
        .into();
        if !view.errors.is_empty() {
            view.overall = "FAIL".into();
        }
    }
    Ok(())
}

fn update(
    view: &mut Snapshot,
    capture: &Mutex<Capture>,
    sent: &AtomicU64,
    late: &AtomicU64,
    begin: Instant,
) {
    let c = capture.lock().unwrap();
    view.counters = c.tracker.counters.clone();
    view.provisional_gaps = c.tracker.provisional_gaps();
    view.first_gap_sequence = c.tracker.first_gap_sequence;
    view.malformed = c.malformed;
    view.foreign = c.foreign;
    view.sent = sent.load(Ordering::Relaxed);
    view.max_send_lateness_us = late.load(Ordering::Relaxed);
    view.elapsed_secs = begin.elapsed().as_secs_f64();
    view.updated_unix_ms = now_ms();
}
