use anyhow::{Result, bail};
use ratatui::{
    DefaultTerminal, Frame,
    crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    style::Color,
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use uuid::Uuid;

use crate::{
    engine::{self, Manifest, Snapshot},
    profile::{self, Profile, Role, Session},
};

mod render;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum View {
    #[default]
    Live,
    Setup,
    Details,
    Help,
}

const FIELDS: [&str; 8] = [
    "Multicast group",
    "UDP port",
    "Interface / source",
    "TTL",
    "UDP payload bytes",
    "Target PPS",
    "Packet count",
    "Drain milliseconds",
];

fn health(s: &Snapshot) -> (&'static str, Color, Color) {
    if s.first_gap_sequence.is_some() || s.provisional_gaps > 0 {
        ("GAP OBSERVED — LATCHED", Color::White, Color::Red)
    } else if s.delivery == "FAIL" || s.state == "ERROR" || !s.errors.is_empty() {
        ("DELIVERY / INSTRUMENT FAILURE", Color::White, Color::Red)
    } else if !s.finished() && engine::now_ms().saturating_sub(s.updated_unix_ms) > 3000 {
        (
            "WORKER UNAVAILABLE — CHECK EVIDENCE",
            Color::Black,
            Color::Yellow,
        )
    } else if s.role == Role::Sender {
        (
            "SENDER ONLY — RECEIVER HEALTH UNKNOWN",
            Color::Black,
            Color::Cyan,
        )
    } else if s.counters.unique > 0 {
        ("NO GAPS OBSERVED", Color::Black, Color::Green)
    } else {
        ("WAITING FOR PACKETS", Color::White, Color::DarkGray)
    }
}

fn transport(s: &Snapshot) -> &'static str {
    match s.state.as_str() {
        "RUNNING" if s.role == Role::Sender => "▶ SENDING — standalone sender",
        "LISTENING" => "▶ RECEIVING — remote sender state unknown",
        "RUNNING" => "▶ SENDING / RECEIVING",
        "PAUSED" if s.role == Role::Sender => "Ⅱ PAUSED — sequence retained",
        "PAUSED" => "Ⅱ PAUSED — receiver still listening",
        "DRAINING" if s.role == Role::Receiver => "■ FINALIZING — receiver draining",
        "DRAINING" => "■ SENDER STOPPED — receiver draining",
        "FINALIZED" => "■ STOPPED — run complete",
        "ABORTED" if s.stop_reason.as_deref() == Some("RESET") => {
            "↺ RESETTING — previous history saved"
        }
        "ABORTED" => "■ STOPPED — operator aborted",
        "ERROR" => "■ STOPPED — error",
        _ => "■ READY / PREFLIGHT",
    }
}

pub struct App {
    pub profile: Profile,
    interfaces: Vec<(String, std::net::Ipv4Addr)>,
    selected: usize,
    editing: Option<String>,
    pub run_dir: Option<PathBuf>,
    pub snapshot: Option<Snapshot>,
    message: String,
    previous: Option<Snapshot>,
    tx_pps: f64,
    rx_pps: f64,
    view: View,
    detail_scroll: u16,
    monitor_root: Option<PathBuf>,
}

impl App {
    pub fn new(profile: Profile) -> Result<Self> {
        Ok(Self {
            profile,
            interfaces: profile::interfaces()?,
            selected: 0,
            editing: None,
            run_dir: None,
            snapshot: None,
            previous: None,
            tx_pps: 0.,
            rx_pps: 0.,
            view: View::Live,
            detail_scroll: 0,
            monitor_root: None,
            message: "Ready. Use 2 Setup to configure.".into(),
        })
    }

    pub fn attach(&mut self, dir: PathBuf) -> Result<()> {
        let m: Manifest = engine::read_json(&dir.join("manifest.json"))?;
        self.profile = m.profile;
        self.run_dir = Some(dir);
        self.refresh();
        Ok(())
    }

    fn active(&self) -> bool {
        self.run_dir.is_some()
            && !self
                .snapshot
                .as_ref()
                .is_some_and(|s| s.finished() && s.stop_reason.as_deref() != Some("RESET"))
    }

    fn controlled(&self) -> bool {
        self.monitor_root.is_some() || self.profile.coordinated
    }

    fn value(&self, n: usize) -> String {
        match n {
            0 => self.profile.group.to_string(),
            1 => self.profile.port.to_string(),
            2 => format!("{} / {}", self.profile.interface, self.profile.source),
            3 => self.profile.ttl.to_string(),
            4 => self.profile.payload_bytes.to_string(),
            5 => self.profile.pps.to_string(),
            6 => self.profile.packets.to_string(),
            _ => self.profile.drain_ms.to_string(),
        }
    }

    fn select_field(&mut self, forward: bool) {
        let fields: &[usize] = if self.profile.role == Role::Receiver {
            &[2]
        } else {
            &[0, 1, 2, 3, 4, 5, 6, 7]
        };
        let current = fields.iter().position(|f| *f == self.selected).unwrap_or(0);
        self.selected =
            fields[(current + if forward { 1 } else { fields.len() - 1 }) % fields.len()];
    }

    fn apply_edit(&mut self, value: &str) -> Result<()> {
        match self.selected {
            0 => self.profile.group = value.parse()?,
            1 => self.profile.port = value.parse()?,
            3 => self.profile.ttl = value.parse()?,
            4 => self.profile.payload_bytes = value.parse()?,
            5 => self.profile.pps = value.parse()?,
            6 => self.profile.packets = value.parse()?,
            7 => self.profile.drain_ms = value.parse()?,
            _ => {}
        }
        Ok(())
    }

    fn cycle_interface(&mut self) {
        if self.interfaces.is_empty() {
            self.message = "No IPv4 interfaces found".into();
            return;
        }
        let current = self
            .interfaces
            .iter()
            .position(|(n, ip)| n == &self.profile.interface && ip == &self.profile.source);
        let next = current.map_or(0, |i| (i + 1) % self.interfaces.len());
        (self.profile.interface, self.profile.source) = self.interfaces[next].clone();
    }

    fn start(&mut self) -> Result<()> {
        self.profile.validate_host()?;
        let m = Manifest {
            schema_version: 1,
            run_id: if self.profile.role == Role::Local {
                Uuid::new_v4()
            } else {
                self.profile.session.as_ref().unwrap().run_id
            },
            profile: self.profile.clone(),
        };
        let dir = PathBuf::from("runs").join(m.run_id.to_string());
        if self.profile.role != Role::Local && dir.exists() {
            return self.load_existing_session(dir);
        }
        fs::create_dir_all("runs")?;
        if let Err(e) = fs::create_dir(&dir) {
            if e.kind() == std::io::ErrorKind::AlreadyExists && self.profile.role != Role::Local {
                return self.load_existing_session(dir);
            }
            return Err(anyhow::anyhow!("Create run {}: {e}", dir.display()));
        }
        engine::write_json(&dir.join("manifest.json"), &m)?;
        engine::write_json(&dir.join("snapshot.json"), &Snapshot::initial(&m))?;
        let log = fs::File::create(dir.join("worker.log"))?;
        let mut cmd = Command::new(std::env::current_exe()?);
        cmd.arg("--worker")
            .arg(fs::canonicalize(&dir)?)
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        // The process deliberately outlives this UI. The STOP marker is the
        // explicit cancellation mechanism, and results remain on disk.
        let mut child = cmd.spawn()?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        self.run_dir = Some(dir);
        self.snapshot = None;
        self.previous = None;
        self.tx_pps = 0.;
        self.rx_pps = 0.;
        self.view = View::Live;
        self.message = match self.profile.role {
            Role::Receiver => "Listening. Start the sender when ready.",
            Role::Sender => "Sending. Delivery health is shown on the receiver.",
            Role::Local => "Running. Reception health stays latched for this run.",
        }
        .into();
        Ok(())
    }

    fn load_existing_session(&mut self, dir: PathBuf) -> Result<()> {
        if !dir.join("manifest.json").exists() || !dir.join("snapshot.json").exists() {
            self.message = "Session directory is initializing or incomplete. Retry shortly or use a fresh session.".into();
            return Ok(());
        }
        self.attach(dir)?;
        self.view = View::Live;
        self.message = if self.snapshot.as_ref().is_some_and(Snapshot::finished) {
            "Session closed. Use a fresh shared session in 2 Setup. Saved results retained."
        } else {
            "Reattached to the existing session; no duplicate worker started."
        }
        .into();
        Ok(())
    }

    fn export_session(&mut self) -> Result<()> {
        let mut local = self.profile.clone();
        local.role = Role::Local;
        local.session = None;
        local.validate_host()?;
        self.profile.session = Some(Session::from_sender(&local));
        self.profile.role = Role::Sender;
        engine::write_json(
            Path::new("session.json"),
            self.profile.session.as_ref().unwrap(),
        )?;
        self.message = "Saved session.json. Copy to receivers; start receivers first.".into();
        Ok(())
    }

    fn import_session(&mut self) -> Result<()> {
        let s: Session = engine::read_json(Path::new("session.json"))?;
        s.apply(&mut self.profile);
        self.profile.role = Role::Receiver;
        self.selected = 2;
        self.message = "Session loaded. Choose this host's interface, then s to listen.".into();
        Ok(())
    }

    fn refresh(&mut self) {
        if let Some(root) = &self.monitor_root
            && let Ok(current) = engine::read_json::<PathBuf>(&root.join("current.json"))
            && self.run_dir.as_ref() != Some(&current)
        {
            match self.attach(current) {
                Ok(()) => {
                    self.message =
                        "Controller prepared a new session. Use the controller window for controls."
                            .into()
                }
                Err(e) => self.message = format!("Cannot follow managed session: {e:#}"),
            }
            return;
        }
        // The worker owns reset/restart, including while the UI is detached.
        // Follow at most one successor per refresh; repeated resets never block
        // rendering or overwrite a previous run's evidence.
        if let Some(dir) = &self.run_dir
            && let Ok(next) = engine::read_json::<PathBuf>(&dir.join("next_run.json"))
        {
            match engine::read_json::<Manifest>(&next.join("manifest.json")) {
                Ok(m) => {
                    self.profile = m.profile;
                    self.run_dir = Some(next);
                    self.snapshot = None;
                    self.previous = None;
                    self.tx_pps = 0.;
                    self.rx_pps = 0.;
                    self.message = "Reset complete: new run ID, sequence 1, fresh health history. Previous evidence retained.".into();
                }
                Err(e) => self.message = format!("Cannot follow reset run: {e:#}"),
            }
        }
        let Some(dir) = &self.run_dir else {
            return;
        };
        match engine::read_json::<Snapshot>(&dir.join("snapshot.json")) {
            Ok(new) => {
                if let Some(old) = &self.previous {
                    let dt = new.elapsed_secs - old.elapsed_secs;
                    if dt > 0. {
                        self.tx_pps = new.sent.saturating_sub(old.sent) as f64 / dt;
                        self.rx_pps =
                            new.counters.unique.saturating_sub(old.counters.unique) as f64 / dt;
                    }
                }
                self.previous = Some(new.clone());
                self.snapshot = Some(new);
            }
            Err(e) => self.message = format!("Cannot read worker snapshot: {e:#}"),
        }
    }

    pub fn run(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        loop {
            self.refresh();
            terminal.draw(|frame| self.draw(frame))?;
            if !event::poll(Duration::from_millis(250))? {
                continue;
            }
            let Event::Key(key) = event::read()? else {
                continue;
            };
            if key.kind != KeyEventKind::Press {
                continue;
            }
            if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
                return Ok(());
            }
            if let Some(mut text) = self.editing.take() {
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Enter => {
                        self.message = match self.apply_edit(&text) {
                            Ok(()) => "Field updated; v validates profile".into(),
                            Err(e) => format!("Invalid value: {e}"),
                        };
                    }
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
                continue;
            }
            if self.controlled()
                && (matches!(
                    key.code,
                    KeyCode::Char(
                        's' | 'p' | ' ' | 'x' | 'r' | 'f' | 'i' | 'm' | 'e' | 'o' | 'w' | 'l' | 'v'
                    )
                ) || (key.code == KeyCode::Enter && self.view == View::Setup))
            {
                self.message =
                    "Controller-managed endpoint. Use the controller window for controls.".into();
                continue;
            }
            let action: Result<()> = (|| {
                match key.code {
                    KeyCode::Char('q') => return Ok(()),
                    KeyCode::Esc | KeyCode::Char('1') => self.view = View::Live,
                    KeyCode::Char('2') => {
                        self.view = View::Setup;
                        if self.profile.role == Role::Receiver {
                            self.selected = 2;
                        }
                    }
                    KeyCode::Char('3') => self.view = View::Details,
                    KeyCode::Char('?') => {
                        self.view = if self.view == View::Help {
                            View::Live
                        } else {
                            View::Help
                        }
                    }
                    KeyCode::Down | KeyCode::Tab if self.view == View::Setup => {
                        self.select_field(true)
                    }
                    KeyCode::Up | KeyCode::BackTab if self.view == View::Setup => {
                        self.select_field(false)
                    }
                    KeyCode::Down | KeyCode::PageDown if self.view == View::Details => {
                        self.detail_scroll = self.detail_scroll.saturating_add(1).min(30)
                    }
                    KeyCode::Up | KeyCode::PageUp if self.view == View::Details => {
                        self.detail_scroll = self.detail_scroll.saturating_sub(1)
                    }
                    KeyCode::Enter if self.view == View::Live => {
                        self.view = View::Setup;
                        if self.profile.role == Role::Receiver {
                            self.selected = 2;
                        }
                    }
                    KeyCode::Enter if self.view == View::Setup && !self.active() => {
                        if self.profile.role == Role::Receiver || self.selected == 2 {
                            self.cycle_interface();
                        } else {
                            self.editing = Some(self.value(self.selected));
                        }
                    }
                    KeyCode::Char('i') if self.view == View::Setup && !self.active() => {
                        self.cycle_interface()
                    }
                    KeyCode::Char('m') if self.view == View::Setup && !self.active() => {
                        self.profile.role = match self.profile.role {
                            Role::Local => Role::Sender,
                            Role::Sender => Role::Receiver,
                            Role::Receiver => Role::Local,
                        };
                        self.message = format!(
                            "Role: {:?}. e exports a sender session; o loads a receiver session.",
                            self.profile.role
                        );
                        if self.profile.role == Role::Receiver {
                            self.selected = 2;
                        }
                    }
                    KeyCode::Char('e')
                        if self.view == View::Setup
                            && self.profile.role != Role::Receiver
                            && !self.active() =>
                    {
                        self.export_session()?
                    }
                    KeyCode::Char('o')
                        if self.view == View::Setup
                            && self.profile.role != Role::Sender
                            && !self.active() =>
                    {
                        self.import_session()?
                    }
                    KeyCode::Char('s') if !self.active() => self.start()?,
                    KeyCode::Char('r') if self.profile.role != Role::Local => {
                        self.message = "Network reset needs a fresh shared session: stop, e export on sender, o load on receivers. Local reset is unchanged.".into();
                    }
                    KeyCode::Char('r') if !self.active() => self.start()?,
                    KeyCode::Char('r') if self.active() => {
                        if let Some(dir) = &self.run_dir {
                            fs::write(dir.join("RESET"), b"operator reset\n")?;
                        }
                        self.message = "Reset requested: restarting at sequence 1 with a new run ID; old evidence retained".into();
                    }
                    KeyCode::Char('s')
                        if self
                            .run_dir
                            .as_ref()
                            .is_some_and(|d| d.join("PAUSE").exists()) =>
                    {
                        if let Some(dir) = &self.run_dir {
                            fs::remove_file(dir.join("PAUSE"))?;
                        }
                        self.message = "Resuming. Sequence history retained.".into();
                    }
                    KeyCode::Char('p') | KeyCode::Char(' ')
                        if self.profile.role != Role::Receiver
                            && self.active()
                            && self.snapshot.as_ref().is_none_or(|s| {
                                matches!(s.state.as_str(), "PREFLIGHT" | "RUNNING" | "PAUSED")
                            }) =>
                    {
                        if let Some(dir) = &self.run_dir {
                            let marker = dir.join("PAUSE");
                            if marker.exists() {
                                fs::remove_file(marker)?;
                                self.message = "Resuming. Sequence history retained.".into();
                            } else {
                                fs::write(marker, b"operator pause\n")?;
                                self.message = "Pausing. Sequence history retained.".into();
                            }
                        }
                    }
                    KeyCode::Char('v') if self.view == View::Setup => {
                        self.profile.validate_host()?;
                        self.message = "Profile valid. See Details for measurement scope.".into();
                    }
                    KeyCode::Char('w') if self.view == View::Setup => {
                        engine::write_json(Path::new("profile.json"), &self.profile)?;
                        self.message = "Saved profile.json".into();
                    }
                    KeyCode::Char('l') if self.view == View::Setup && !self.active() => {
                        let p: Profile = engine::read_json(Path::new("profile.json"))?;
                        p.validate_host()?;
                        self.profile = p;
                        self.message = "Loaded profile.json".into();
                    }
                    KeyCode::Char('x') if self.active() => {
                        if let Some(dir) = &self.run_dir {
                            fs::write(dir.join("STOP"), b"operator abort\n")?;
                        }
                        self.message = "Abort requested; preserving partial results".into();
                    }
                    KeyCode::Char('f') if self.profile.role == Role::Receiver && self.active() => {
                        if let Some(dir) = &self.run_dir {
                            fs::write(
                                dir.join("FINISH"),
                                b"operator confirmed sender completed\n",
                            )?;
                        }
                        self.message = "Finalizing receiver after drain; missing first/last/all packets count as loss. Use only after sender completed.".into();
                    }
                    _ => {}
                }
                Ok(())
            })();
            if key.code == KeyCode::Char('q') {
                return Ok(());
            }
            if let Err(e) = action {
                self.message = format!("{e:#}");
            }
        }
    }

    pub fn draw(&self, f: &mut Frame) {
        render::draw(self, f);
    }
}

pub fn launch(profile: Profile, attach: Option<PathBuf>) -> Result<()> {
    use std::io::IsTerminal;
    if !std::io::stdin().is_terminal() {
        bail!("The TUI needs a terminal; use --smoke for a headless local check");
    }
    let mut app = App::new(profile)?;
    if let Some(dir) = attach {
        app.attach(dir)?;
    } else if app.profile.role != Role::Local
        && let Some(session) = &app.profile.session
    {
        let dir = PathBuf::from("runs").join(session.run_id.to_string());
        if dir.join("manifest.json").exists() {
            app.load_existing_session(dir)?;
        }
    }
    ratatui::run(|terminal| app.run(terminal))
}

pub fn watch(root: &Path) -> Result<()> {
    use std::io::IsTerminal;
    if !std::io::stdin().is_terminal() {
        bail!("The endpoint monitor needs a terminal");
    }
    let info: crate::agent::Info = engine::read_json(&root.join("registration.json"))?;
    let mut app = App::new(Profile {
        role: info.role,
        ..Profile::default()
    })?;
    app.monitor_root = Some(root.into());
    app.message = "Controller managed. Waiting for a prepared session.".into();
    ratatui::run(|terminal| app.run(terminal))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn standalone_sender_cannot_claim_receiver_health() {
        let mut s = received();
        s.role = Role::Sender;
        s.state = "RUNNING".into();
        assert_eq!(health(&s).2, Color::Cyan);
        assert!(transport(&s).contains("standalone sender"));
        s.role = Role::Receiver;
        s.state = "LISTENING".into();
        assert_eq!(health(&s).2, Color::Green);
        assert!(transport(&s).contains("remote sender state unknown"));
    }
    fn received() -> Snapshot {
        let mut s = Snapshot::initial(&Manifest {
            schema_version: 1,
            run_id: Uuid::nil(),
            profile: Profile::default(),
        });
        s.counters.unique = 1;
        s
    }

    #[test]
    fn green_survives_pause_stop_and_serialized_reattach() {
        let mut s = received();
        for state in ["RUNNING", "PAUSED", "RUNNING", "ABORTED", "FINALIZED"] {
            s.state = state.into();
            assert_eq!(health(&s).2, Color::Green, "{state}");
        }
        let restored: Snapshot = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(health(&restored).2, Color::Green);
        assert!(transport(&restored).starts_with('■'));
    }

    #[test]
    fn gap_stays_red_after_recovery_pause_stop_and_reattach() {
        let mut s = received();
        s.first_gap_sequence = Some(2);
        // A late reordered arrival can clear live gaps and complete delivery.
        s.provisional_gaps = 0;
        s.delivery = "COMPLETE".into();
        for state in ["RUNNING", "PAUSED", "FINALIZED", "ABORTED"] {
            s.state = state.into();
            let restored: Snapshot =
                serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
            assert_eq!(health(&restored).2, Color::Red, "{state}");
        }
        let fresh = received();
        assert_eq!(health(&fresh).2, Color::Green);
    }

    #[test]
    fn draws_large_green_or_red_panel_and_transport_state() {
        let mut app = App::new(Profile::default()).unwrap();
        let mut s = received();
        s.state = "PAUSED".into();
        app.snapshot = Some(s);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 40)).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        assert_eq!(terminal.backend().buffer()[(100, 20)].bg, Color::Green);
        app.snapshot.as_mut().unwrap().first_gap_sequence = Some(2);
        app.snapshot.as_mut().unwrap().state = "FINALIZED".into();
        terminal.draw(|f| app.draw(f)).unwrap();
        assert_eq!(terminal.backend().buffer()[(100, 20)].bg, Color::Red);
    }
    #[test]
    fn draws_configuration_and_honest_measurement_labels() {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 40)).unwrap();
        let mut app = App::new(Profile::default()).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("Timing unqualified"));
        assert!(text.contains("No active run"));
        assert!(!text.contains("Max send lateness"));
        assert!(!text.contains("Session:"));
        app.view = View::Setup;
        terminal.draw(|f| app.draw(f)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("Multicast group"));
    }

    #[test]
    fn live_views_are_role_specific_and_fit_a_standard_terminal() {
        for role in [Role::Sender, Role::Receiver] {
            let mut app = App::new(Profile {
                role,
                ..Profile::default()
            })
            .unwrap();
            let mut s = received();
            s.role = role;
            s.state = if role == Role::Sender {
                "RUNNING"
            } else {
                "LISTENING"
            }
            .into();
            s.sent = 123;
            app.snapshot = Some(s);
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
            terminal.draw(|f| app.draw(f)).unwrap();
            let text: String = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect();
            if role == Role::Sender {
                assert!(text.contains("SENDER  →  MULTICAST"));
                assert!(text.contains("packets sent"));
                assert!(!text.contains("packets received"));
                assert!(!text.contains("f Finish"));
            } else {
                assert!(text.contains("RECEIVER  ←  MULTICAST"));
                assert!(text.contains("NO GAPS OBSERVED"));
                assert!(text.contains("packets received"));
                assert!(!text.contains("packets sent"));
                assert!(!text.contains("p Pause"));
            }
            assert!(text.contains("3 Details"));
            assert!(text.contains("q Detach"));
            assert!(!text.contains("Missing ranges"));
        }
    }
}
