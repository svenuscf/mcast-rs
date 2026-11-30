use anyhow::{Result, bail};
use ratatui::{
    DefaultTerminal, Frame,
    crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    layout::{Constraint, Layout},
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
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
    profile::{self, Profile},
};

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
}

impl App {
    pub fn new(profile: Profile) -> Result<Self> {
        Ok(Self { profile, interfaces: profile::interfaces()?, selected: 0, editing: None,
            run_dir: None, snapshot: None, previous: None, tx_pps: 0., rx_pps: 0.,
            message: "Choose interface explicitly. Enter edits a field; i cycles interface. No traffic until s.".into() })
    }

    pub fn attach(&mut self, dir: PathBuf) -> Result<()> {
        let m: Manifest = engine::read_json(&dir.join("manifest.json"))?;
        self.profile = m.profile;
        self.run_dir = Some(dir);
        self.refresh();
        Ok(())
    }

    fn active(&self) -> bool {
        self.run_dir.is_some() && !self.snapshot.as_ref().is_some_and(Snapshot::finished)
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
            run_id: Uuid::new_v4(),
            profile: self.profile.clone(),
        };
        let dir = PathBuf::from("runs").join(m.run_id.to_string());
        fs::create_dir_all(&dir)?;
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
        self.message = "Local worker started; q detaches, x aborts. Timing is UNQUALIFIED.".into();
        Ok(())
    }

    fn refresh(&mut self) {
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
            let action: Result<()> = (|| {
                match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => return Ok(()),
                    KeyCode::Down | KeyCode::Tab => self.selected = (self.selected + 1) % FIELDS.len(),
                    KeyCode::Up | KeyCode::BackTab => self.selected = (self.selected + FIELDS.len() - 1) % FIELDS.len(),
                    KeyCode::Enter if !self.active() => {
                        if self.selected == 2 { self.cycle_interface(); }
                        else { self.editing = Some(self.value(self.selected)); }
                    }
                    KeyCode::Char('i') if !self.active() => self.cycle_interface(),
                    KeyCode::Char('s') if !self.active() => self.start()?,
                    KeyCode::Char('v') => {
                        self.profile.validate_host()?;
                        self.message = "Profile valid. ASM; IGMP system default/unverified; assumes path MTU >=1500. Not a timing qualification.".into();
                    }
                    KeyCode::Char('w') => {
                        engine::write_json(Path::new("profile.json"), &self.profile)?;
                        self.message = "Saved profile.json".into();
                    }
                    KeyCode::Char('l') if !self.active() => {
                        let p: Profile = engine::read_json(Path::new("profile.json"))?;
                        p.validate_host()?; self.profile = p;
                        self.message = "Loaded profile.json".into();
                    }
                    KeyCode::Char('x') if self.active() => {
                        if let Some(dir) = &self.run_dir { fs::write(dir.join("STOP"), b"operator abort\n")?; }
                        self.message = "Abort requested; preserving partial results".into();
                    }
                    KeyCode::Char('?') => self.message = "Enter edit; i interface; v validate; s start; x abort; w/l save/load profile.json; q detach. Reattach: --attach RUN_DIR".into(),
                    _ => {},
                }
                Ok(())
            })();
            if matches!(key.code, KeyCode::Char('q') | KeyCode::Esc) {
                return Ok(());
            }
            if let Err(e) = action {
                self.message = format!("{e:#}");
            }
        }
    }

    pub fn draw(&self, f: &mut Frame) {
        let rows = Layout::vertical([
            Constraint::Length(3),
            Constraint::Min(10),
            Constraint::Length(5),
        ])
        .split(f.area());
        f.render_widget(Paragraph::new("mcast-rs  /  multicast delivery instrument  /  prototype 0.1\nOne local ASM stream • Timing UNQUALIFIED • No distributed acceptance verdict")
            .style(Style::default().fg(Color::Cyan)), rows[0]);
        let columns = Layout::horizontal([Constraint::Percentage(48), Constraint::Percentage(52)])
            .split(rows[1]);
        let mut fields = Vec::new();
        for (i, label) in FIELDS.iter().enumerate() {
            let value = if i == self.selected {
                self.editing.clone().unwrap_or_else(|| self.value(i))
            } else {
                self.value(i)
            };
            let mark = if i == self.selected { ">" } else { " " };
            let style = if i == self.selected {
                Style::default().fg(Color::Yellow)
            } else {
                Style::default()
            };
            fields.push(Line::from(Span::styled(
                format!("{mark} {label}: {value}"),
                style,
            )));
        }
        fields.extend([
            Line::from(""),
            Line::from("IPv4 UDP / ASM / IGMP: system default, unverified"),
            Line::from("PIM: external network prerequisite"),
            Line::from(format!(
                "Estimated duration: {:.1}s + drain",
                self.profile.packets as f64 / self.profile.pps.max(1) as f64
            )),
            Line::from("Payload includes 40-byte test header; MTU assumption: 1500"),
            Line::from(if self.active() {
                "LOCKED during run"
            } else {
                "Enter edits • i selects interface • s starts traffic"
            }),
        ]);
        f.render_widget(
            Paragraph::new(fields)
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title(" Stream configuration "),
                )
                .wrap(Wrap { trim: false }),
            columns[0],
        );
        let stats = if let Some(s) = &self.snapshot {
            let stale = !s.finished() && engine::now_ms().saturating_sub(s.updated_unix_ms) > 3000;
            format!(
                "State: {}{}\nRun: {}\nElapsed: {:.1}s\nLocal receiver: 1 expected\n\nSent: {} / {}\nUnique received: {}\nLive TX / RX: {:.1} / {:.1} PPS\nProvisional gaps: {}\nDuplicates / reordered: {} / {}\nMalformed / foreign / invalid seq: {} / {} / {}\nMax sender deadline lateness: {} us\n\nDelivery: {}\nTiming: {}\nOverall: {}\nMissing ranges (first 8): {:?}\n{}\nEvidence: {}",
                s.state,
                if stale {
                    " — STALE WORKER; evidence incomplete"
                } else {
                    ""
                },
                s.run_id,
                s.elapsed_secs,
                s.sent,
                s.expected_packets,
                s.counters.unique,
                self.tx_pps,
                self.rx_pps,
                s.provisional_gaps,
                s.counters.duplicates,
                s.counters.reordered,
                s.malformed,
                s.foreign,
                s.counters.invalid_sequence,
                s.max_send_lateness_us,
                s.delivery,
                s.timing,
                s.overall,
                &s.missing_ranges[..s.missing_ranges.len().min(8)],
                s.errors.join("\n"),
                self.run_dir
                    .as_ref()
                    .map_or(String::new(), |p| p.display().to_string())
            )
        } else {
            "No active run.\n\nChoose an explicit interface, edit the stream,\nvalidate with v, then start with s.\n\nThis prototype receives its own multicast locally.\nIt does not prove routed delivery or clock alignment.\n\nResults are saved automatically under runs/.".into()
        };
        f.render_widget(
            Paragraph::new(stats)
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title(" Live delivery / results "),
                )
                .wrap(Wrap { trim: false }),
            columns[1],
        );
        f.render_widget(Paragraph::new(format!("{}\n↑/↓ select  Enter edit  i interface  v validate  s start  x abort  w/l save/load  ? help  q detach", self.message))
            .block(Block::default().borders(Borders::ALL).title(" Operator ")).wrap(Wrap { trim: false }), rows[2]);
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
    }
    ratatui::run(|terminal| app.run(terminal))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn draws_configuration_and_honest_measurement_labels() {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 40)).unwrap();
        let app = App::new(Profile::default()).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("Timing UNQUALIFIED"));
        assert!(text.contains("Multicast group"));
        assert!(text.contains("No active run"));
    }
}
