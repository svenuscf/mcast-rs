//! Authenticated-process control protocol. No listening network socket is opened.
use crate::{
    engine::{self, Manifest, Snapshot},
    profile::{self, Profile, Role},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufRead, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use uuid::Uuid;

pub const PROTOCOL: u32 = 1;
pub const MAX_FRAME: usize = 512 * 1024;
pub const CHUNK_BYTES: usize = 32 * 1024;

pub fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}

/// Kernel-owned locks survive neither a crash nor descriptor closure. A lock
/// filename alone must never be mistaken for proof that a process is alive.
pub struct ProcessLock {
    _file: File,
}
impl ProcessLock {
    pub fn acquire(path: &Path) -> Result<Self> {
        use std::os::fd::AsRawFd;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)?;
        // SAFETY: file owns a valid descriptor for the entire lifetime of lock.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(std::io::Error::last_os_error())
                .context("Another process already owns this control directory");
        }
        Ok(Self { _file: file })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Info {
    pub protocol: u32,
    pub version: String,
    pub role: Role,
    pub host: String,
    pub interfaces: Vec<(String, std::net::Ipv4Addr)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Request {
    pub protocol: u32,
    pub id: Uuid,
    pub controller: Uuid,
    pub command: Operation,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Operation {
    Hello,
    Prepare {
        profile: Profile,
        round_digest: String,
    },
    Status {
        run: Uuid,
    },
    Start {
        run: Uuid,
    },
    Pause {
        run: Uuid,
    },
    Resume {
        run: Uuid,
    },
    Stop {
        run: Uuid,
    },
    Finalize {
        run: Uuid,
    },
    Evidence {
        run: Uuid,
        offset: usize,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Status {
    pub snapshot: Snapshot,
    pub round_digest: String,
    pub fresh: bool,
    pub ranges_truncated: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Reply {
    Info(Info),
    Status(Box<Status>),
    Chunk {
        offset: usize,
        total: usize,
        sha256: String,
        data: String,
    },
    Ack,
    Absent,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Response {
    pub protocol: u32,
    pub id: Uuid,
    pub result: std::result::Result<Reply, String>,
}

#[derive(Serialize, Deserialize)]
struct Ownership {
    controller: Uuid,
    round_digest: String,
}

pub fn spawn_worker(dir: &Path) -> Result<()> {
    let log = File::create(dir.join("worker.log"))?;
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg("--worker")
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    use std::os::unix::process::CommandExt;
    cmd.process_group(0);
    let mut child = cmd.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn owned(root: &Path, controller: Uuid, run: Uuid) -> Result<(PathBuf, Ownership)> {
    let dir = root.join(run.to_string());
    let owner: Ownership = engine::read_json(&dir.join("coordination.json"))?;
    ensure!(
        owner.controller == controller,
        "Run is owned by a different controller"
    );
    Ok((dir, owner))
}

fn status(dir: &Path, owner: Ownership) -> Result<Reply> {
    let mut snapshot: Snapshot = engine::read_json(&dir.join("snapshot.json"))?;
    let fresh =
        snapshot.finished() || engine::now_ms().saturating_sub(snapshot.updated_unix_ms) <= 3000;
    let ranges_truncated = snapshot.missing_ranges.len() > 64;
    snapshot.missing_ranges.truncate(64);
    Ok(Reply::Status(Box::new(Status {
        snapshot,
        round_digest: owner.round_digest,
        fresh,
        ranges_truncated,
    })))
}

fn dispatch(root: &Path, role: Role, request: &Request) -> Result<Reply> {
    ensure!(
        request.protocol == PROTOCOL && !request.controller.is_nil(),
        "Unsupported protocol or invalid controller identity"
    );
    if let Operation::Hello = request.command {
        return Ok(Reply::Info(Info {
            protocol: PROTOCOL,
            version: env!("CARGO_PKG_VERSION").into(),
            role,
            host: std::env::var("HOSTNAME").unwrap_or_else(|_| "local-host".into()),
            interfaces: profile::interfaces()?,
        }));
    }
    if let Operation::Prepare {
        profile,
        round_digest,
    } = &request.command
    {
        ensure!(
            profile.coordinated && profile.role == role,
            "Prepared profile does not match this managed endpoint role"
        );
        profile.validate_host()?;
        ensure!(
            round_digest.len() == 64 && round_digest.bytes().all(|c| c.is_ascii_hexdigit()),
            "Invalid round digest"
        );
        let run = profile.session.as_ref().context("Missing session")?.run_id;
        let dir = root.join(run.to_string());
        if dir.exists() {
            let (dir, owner) = owned(root, request.controller, run)?;
            let previous: Manifest = engine::read_json(&dir.join("manifest.json"))?;
            ensure!(
                previous.profile == *profile && owner.round_digest == *round_digest,
                "Existing run differs from prepare request"
            );
            return status(&dir, owner);
        }
        if let Ok(current) = engine::read_json::<PathBuf>(&root.join("current.json")) {
            let previous: Snapshot = engine::read_json(&current.join("snapshot.json"))
                .context("Previous run has incomplete evidence; refusing to replace it")?;
            ensure!(
                previous.finished(),
                "An existing run is still active; stop it before preparing another"
            );
        }
        fs::create_dir(&dir)?;
        let m = Manifest {
            schema_version: 1,
            run_id: run,
            profile: profile.clone(),
        };
        let owner = Ownership {
            controller: request.controller,
            round_digest: round_digest.clone(),
        };
        engine::write_json(&dir.join("manifest.json"), &m)?;
        engine::write_json(&dir.join("coordination.json"), &owner)?;
        engine::write_json(&dir.join("snapshot.json"), &Snapshot::initial(&m))?;
        spawn_worker(&dir)?;
        engine::write_json(&root.join("current.json"), &dir)?;
        return Ok(Reply::Ack);
    }
    let run = match request.command {
        Operation::Status { run }
        | Operation::Start { run }
        | Operation::Pause { run }
        | Operation::Resume { run }
        | Operation::Stop { run }
        | Operation::Finalize { run }
        | Operation::Evidence { run, .. } => run,
        _ => unreachable!(),
    };
    if matches!(request.command, Operation::Status { .. }) && !root.join(run.to_string()).exists() {
        return Ok(Reply::Absent);
    }
    let (dir, owner) = owned(root, request.controller, run)?;
    if let Operation::Status { .. } = request.command {
        return status(&dir, owner);
    }
    if let Operation::Evidence { offset, .. } = request.command {
        let bytes = fs::read(dir.join("result.json"))?;
        ensure!(offset <= bytes.len(), "Evidence offset is out of range");
        let end = (offset + CHUNK_BYTES).min(bytes.len());
        // Evidence JSON uses ASCII output for this schema apart from diagnostic
        // errors; choose a UTF-8 boundary rather than splitting a character.
        let mut end = end;
        while end < bytes.len() && (bytes[end] & 0xc0) == 0x80 {
            end -= 1;
        }
        return Ok(Reply::Chunk {
            offset,
            total: bytes.len(),
            sha256: format!("{:x}", Sha256::digest(&bytes)),
            data: String::from_utf8(bytes[offset..end].to_vec())?,
        });
    }
    let s: Snapshot = engine::read_json(&dir.join("snapshot.json"))?;
    if s.finished() {
        return Ok(Reply::Ack);
    }
    match request.command {
        Operation::Start { .. } => {
            ensure!(role == Role::Sender, "Only a sender can start traffic");
            fs::write(dir.join("GO"), b"controller authorized\n")?;
        }
        Operation::Pause { .. } => {
            ensure!(role == Role::Sender, "Pause belongs to sender");
            fs::write(dir.join("PAUSE"), b"controller pause\n")?;
        }
        Operation::Resume { .. } => {
            ensure!(role == Role::Sender, "Resume belongs to sender");
            match fs::remove_file(dir.join("PAUSE")) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            };
        }
        Operation::Stop { .. } => fs::write(dir.join("STOP"), b"controller stop\n")?,
        Operation::Finalize { .. } => {
            ensure!(role == Role::Receiver, "Only receivers finalize delivery");
            fs::write(
                dir.join("FINISH"),
                b"controller confirmed sender complete\n",
            )?;
        }
        _ => bail!("Invalid operation"),
    }
    Ok(Reply::Ack)
}

pub fn read_frame(reader: &mut impl BufRead) -> Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    let read = reader
        .take((MAX_FRAME + 1) as u64)
        .read_until(b'\n', &mut bytes)?;
    if read == 0 {
        return Ok(None);
    }
    ensure!(
        bytes.len() <= MAX_FRAME && bytes.last() == Some(&b'\n'),
        "Control frame is oversized or incomplete"
    );
    Ok(Some(bytes))
}

pub fn serve(role: Role, root: &Path) -> Result<()> {
    ensure!(
        role != Role::Local,
        "Agent must have a sender or receiver role"
    );
    fs::create_dir_all(root)?;
    let root = fs::canonicalize(root)?;
    let _lock = ProcessLock::acquire(&root.join("agent.lock"))?;
    engine::write_json(
        &root.join("registration.json"),
        &Info {
            protocol: PROTOCOL,
            version: env!("CARGO_PKG_VERSION").into(),
            role,
            host: std::env::var("HOSTNAME").unwrap_or_else(|_| "local-host".into()),
            interfaces: profile::interfaces()?,
        },
    )?;
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    while let Some(bytes) = read_frame(&mut input)? {
        let request: Request = serde_json::from_slice(&bytes).context("Invalid control frame")?;
        let response = Response {
            protocol: PROTOCOL,
            id: request.id,
            result: dispatch(&root, role, &request).map_err(|e| format!("{e:#}")),
        };
        let encoded = serde_json::to_vec(&response)?;
        ensure!(
            encoded.len() < MAX_FRAME,
            "Control response exceeds frame limit"
        );
        output.write_all(&encoded)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_protocol_rejects_incomplete_and_oversized_frames() {
        assert!(read_frame(&mut std::io::Cursor::new(b"{}".to_vec())).is_err());
        assert!(read_frame(&mut std::io::Cursor::new(vec![b'x'; MAX_FRAME + 1])).is_err());
        assert_eq!(
            read_frame(&mut std::io::Cursor::new(b"{}\n".to_vec()))
                .unwrap()
                .unwrap(),
            b"{}\n"
        );
    }
    #[test]
    fn locks_are_exclusive_and_release_when_owner_exits_scope() {
        let dir = std::env::temp_dir().join(format!("mcast-lock-{}", Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let first = ProcessLock::acquire(&dir.join("lock")).unwrap();
        assert!(ProcessLock::acquire(&dir.join("lock")).is_err());
        drop(first);
        drop(ProcessLock::acquire(&dir.join("lock")).unwrap());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn another_controller_cannot_start_a_run() {
        let root = std::env::temp_dir().join(format!("mcast-owner-{}", Uuid::new_v4()));
        let run = Uuid::new_v4();
        let dir = root.join(run.to_string());
        fs::create_dir_all(&dir).unwrap();
        engine::write_json(
            &dir.join("coordination.json"),
            &Ownership {
                controller: Uuid::new_v4(),
                round_digest: "0".repeat(64),
            },
        )
        .unwrap();
        let request = Request {
            protocol: PROTOCOL,
            id: Uuid::new_v4(),
            controller: Uuid::new_v4(),
            command: Operation::Start { run },
        };
        assert!(dispatch(&root, Role::Sender, &request).is_err());
        assert!(!dir.join("GO").exists());
        fs::remove_dir_all(root).unwrap();
    }
}
