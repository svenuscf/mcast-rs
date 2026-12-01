use crate::{
    controller::{self, Action, Config, Management, Stream, View},
    engine,
};
use anyhow::{Result, bail};
use ratatui::{
    Frame,
    crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    layout::{Alignment, Constraint, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};
use std::{
    io::IsTerminal,
    path::{Path, PathBuf},
    time::Duration,
};

const FIELDS: [&str; 8] = [
    "Multicast group",
    "UDP port",
    "Payload bytes",
    "Target PPS",
    "Packet count",
    "TTL",
    "Drain milliseconds",
    "Multicast DSCP (0–63)",
];
struct App {
    root: PathBuf,
    config: Config,
    snapshot: Option<View>,
    page: u8,
    selected: usize,
    draft: Stream,
    management: Management,
    editing: Option<String>,
    notice: Option<String>,
    scroll: u16,
}

impl App {
    fn values(&self) -> Vec<String> {
        if self.page == 4 {
            return vec![
                self.management.poll_ms.to_string(),
                self.management.telemetry_bytes_per_sec.to_string(),
                self.management.evidence_bytes_per_sec.to_string(),
                self.management
                    .ssh_dscp
                    .map_or("default".into(), |d| d.to_string()),
            ];
        }
        vec![
            self.draft.group.to_string(),
            self.draft.port.to_string(),
            self.draft.payload_bytes.to_string(),
            self.draft.pps.to_string(),
            self.draft.packets.to_string(),
            self.draft.ttl.to_string(),
            self.draft.drain_ms.to_string(),
            self.draft.dscp.to_string(),
        ]
    }
    fn edit(&mut self, text: &str) -> Result<()> {
        if self.page == 4 {
            match self.selected {
                0 => self.management.poll_ms = text.parse()?,
                1 => self.management.telemetry_bytes_per_sec = text.parse()?,
                2 => self.management.evidence_bytes_per_sec = text.parse()?,
                _ => {
                    self.management.ssh_dscp = if text.trim() == "default" {
                        None
                    } else {
                        Some(text.parse()?)
                    }
                }
            }
            return Ok(());
        }
        match self.selected {
            0 => self.draft.group = text.parse()?,
            1 => self.draft.port = text.parse()?,
            2 => self.draft.payload_bytes = text.parse()?,
            3 => self.draft.pps = text.parse()?,
            4 => self.draft.packets = text.parse()?,
            5 => self.draft.ttl = text.parse()?,
            6 => self.draft.drain_ms = text.parse()?,
            _ => self.draft.dscp = text.parse()?,
        }
        Ok(())
    }
    fn draw(&self, f: &mut Frame) {
        let stream = if self.page == 2 {
            &self.config.stream
        } else {
            self.snapshot
                .as_ref()
                .map_or(&self.config.stream, |s| &s.stream)
        };
        let rows = Layout::vertical([
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Min(5),
            Constraint::Length(3),
        ])
        .split(f.area());
        f.render_widget(
            Paragraph::new(format!(
                "CONTROLLER  ·  1 SENDER / {} RECEIVER{}",
                self.config.receivers.len(),
                if self.config.receivers.len() == 1 {
                    ""
                } else {
                    "S"
                }
            ))
            .alignment(Alignment::Center)
            .style(
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )
            .block(Block::default().borders(Borders::ALL).title(" mcast-rs ")),
            rows[0],
        );
        f.render_widget(
            Paragraph::new(format!(
                " {}:{}   ·   {} packets   ·   {} PPS\n Receivers: {}",
                stream.group,
                stream.port,
                stream.packets,
                stream.pps,
                self.config
                    .receivers
                    .iter()
                    .map(|e| e.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
            rows[1],
        );
        let mut style = Style::default();
        let body = match self.page {
            2 | 4 => {
                let fields = if self.page == 4 {
                    &[
                        "Poll milliseconds",
                        "Telemetry JSON B/s",
                        "Evidence JSON B/s",
                        "SSH DSCP / default",
                    ][..]
                } else {
                    &FIELDS[..]
                };
                let mut lines = self
                    .values()
                    .iter()
                    .enumerate()
                    .map(|(i, v)| {
                        format!(
                            " {} {:22} {}",
                            if i == self.selected { ">" } else { " " },
                            fields[i],
                            if i == self.selected {
                                self.editing.as_deref().unwrap_or(v)
                            } else {
                                v
                            }
                        )
                    })
                    .collect::<Vec<_>>();
                lines.extend([
                    String::new(),
                    " Enter edit · w Apply for next run".into(),
                    " Endpoint registration is fixed in the controller config.".into(),
                ]);
                if self.page == 4 {
                    lines.extend([
                        " Rates pace JSON payloads; SSH wire overhead is extra.".into(),
                        " Readiness, Stop and Pause bypass telemetry pacing.".into(),
                        " SSH marking applies to client outbound traffic only.".into(),
                    ]);
                }
                lines.join("\n")
            }
            3 => {
                let mut lines = vec![
                    format!("State directory: {}", self.root.display()),
                    "Readiness = joined sockets; forwarding is not qualified".into(),
                    "Timing UNQUALIFIED; no cross-receiver arrival comparison yet".into(),
                ];
                if let Some(s) = &self.snapshot {
                    lines.extend([
                        format!("Controller: {}", s.controller_id),
                        format!("Run: {:?}", s.run_id),
                        format!("Delivery: {} · Overall: {}", s.delivery, s.overall),
                        format!("Saved report: {:?}", s.report),
                        format!(
                            "Data DSCP: {} · polling >= {} ms",
                            s.stream.dscp, s.management.poll_ms
                        ),
                        format!(
                            "JSON bytes: telemetry={} evidence={}",
                            s.telemetry_json_bytes, s.evidence_json_bytes
                        ),
                        String::new(),
                    ]);
                    for e in &s.endpoints {
                        lines.push(format!(
                            "{} [{:?}] {} {}",
                            e.id,
                            e.role,
                            if e.connected { "connected" } else { "offline" },
                            e.status.as_ref().map_or("unprepared", |s| s.state.as_str())
                        ));
                        if let Some(polled) = e.polled_unix_ms {
                            lines.push(format!(
                                "  last poll {} ms ago",
                                engine::now_ms().saturating_sub(polled)
                            ));
                        }
                        if let Some(status) = &e.status {
                            lines.push(format!(
                                "  sent={} received={} gap={:?}",
                                status.sent, status.counters.unique, status.first_gap_sequence
                            ));
                        }
                        if let Some(err) = &e.error {
                            lines.push(format!("  ERROR: {err}"));
                        }
                    }
                    lines.push(s.message.clone());
                }
                lines.join("\n")
            }
            _ => {
                if let Some(s) = &self.snapshot {
                    let gap = s
                        .endpoints
                        .iter()
                        .filter(|e| {
                            e.status.as_ref().is_some_and(|s| {
                                s.first_gap_sequence.is_some() || s.delivery == "FAIL"
                            })
                        })
                        .map(|e| e.id.as_str())
                        .collect::<Vec<_>>();
                    let error = s.endpoints.iter().any(|e| e.error.is_some());
                    let stale = !["IDLE", "COMPLETE", "ERROR", "SHUTDOWN"]
                        .contains(&s.state.as_str())
                        && engine::now_ms().saturating_sub(s.updated_unix_ms) > 5000;
                    if !gap.is_empty() || s.delivery == "FAIL" {
                        style = Style::default().fg(Color::White).bg(Color::Red);
                    } else if error || stale || s.state == "ERROR" {
                        style = Style::default().fg(Color::Black).bg(Color::Yellow);
                    } else if s
                        .endpoints
                        .iter()
                        .skip(1)
                        .all(|e| e.status.as_ref().is_some_and(|s| s.counters.unique > 0))
                    {
                        style = Style::default().fg(Color::Black).bg(Color::Green);
                    }
                    let counts = s
                        .endpoints
                        .iter()
                        .skip(1)
                        .filter_map(|e| e.status.as_ref().map(|s| s.counters.unique))
                        .collect::<Vec<_>>();
                    let sent = s
                        .endpoints
                        .first()
                        .and_then(|e| e.status.as_ref())
                        .map_or(0, |s| s.sent);
                    format!(
                        "\n{}\n\nReceivers {}: {} / {}\nSent: {} / {}\nReceived per endpoint: {} – {}\n\n{}{}\nTiming unqualified",
                        if stale {
                            "CONTROLLER UNAVAILABLE — CHECK DETAILS"
                        } else {
                            label(&s.state)
                        },
                        if s.state == "PREPARING" {
                            "ready"
                        } else {
                            "reporting"
                        },
                        if s.state == "PREPARING" {
                            s.ready_receivers
                        } else {
                            s.endpoints
                                .iter()
                                .skip(1)
                                .filter(|e| e.connected && e.error.is_none())
                                .count()
                        },
                        s.expected_receivers,
                        sent,
                        s.stream.packets,
                        counts.iter().min().unwrap_or(&0),
                        counts.iter().max().unwrap_or(&0),
                        if s.delivery == "COMPLETE" {
                            "DELIVERY COMPLETE"
                        } else if !gap.is_empty() {
                            "GAP OBSERVED — LATCHED"
                        } else {
                            ""
                        },
                        if gap.is_empty() {
                            String::new()
                        } else {
                            format!("\nAffected: {}", gap.join(", "))
                        }
                    )
                } else {
                    "\nOpening controller…\n\nNo traffic is started until you press s.".into()
                }
            }
        };
        f.render_widget(
            Paragraph::new(body)
                .alignment(if self.page == 1 {
                    Alignment::Center
                } else {
                    Alignment::Left
                })
                .style(style)
                .wrap(Wrap { trim: false })
                .scroll((if self.page == 3 { self.scroll } else { 0 }, 0))
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title(match self.page {
                            2 => " SETUP ",
                            3 => " DETAILS ",
                            4 => " MANAGEMENT ",
                            _ => " COORDINATED RUN ",
                        }),
                ),
            rows[2],
        );
        let message = self
            .notice
            .as_deref()
            .or_else(|| self.snapshot.as_ref().map(|s| s.message.as_str()))
            .unwrap_or("Opening controller");
        f.render_widget(
            Paragraph::new(vec![
                Line::from(Span::styled(
                    "▶ s Start   Ⅱ p Pause/resume   ■ x Stop   ↺ r Reset   q Detach",
                    Style::default().add_modifier(Modifier::BOLD),
                )),
                Line::from("1 Live   2 Setup   3 Details   4 Management"),
                Line::from(message),
            ]),
            rows[3],
        );
    }
}

fn label(state: &str) -> &'static str {
    match state {
        "IDLE" => "■ READY",
        "PREPARING" => "■ WAITING FOR ALL RECEIVERS",
        "RUNNING" => "▶ RUNNING",
        "PAUSED" => "Ⅱ PAUSED",
        "PAUSING" => "Ⅱ PAUSING",
        "RESUMING" => "▶ RESUMING",
        "STOPPING" => "■ STOPPING",
        "FINALIZING" => "■ FINALIZING RECEIVERS",
        "COMPLETE" => "■ STOPPED — EVIDENCE SAVED",
        "ERROR" => "■ ERROR — CHECK ENDPOINTS",
        _ => "■ SHUTDOWN",
    }
}

pub fn launch(config: &Path) -> Result<()> {
    let root = controller::ensure_worker(config)?;
    attach(&root)
}
pub fn attach(root: &Path) -> Result<()> {
    if !std::io::stdin().is_terminal() {
        bail!("Controller UI needs a terminal; use --controller-command for scripted controls");
    }
    let config: Config = engine::read_json(&root.join("config.json"))?;
    let mut app = App {
        root: root.into(),
        draft: config.stream.clone(),
        management: config.management.clone(),
        config,
        snapshot: None,
        page: 1,
        selected: 0,
        editing: None,
        notice: None,
        scroll: 0,
    };
    ratatui::run(|terminal| -> Result<()> {
        loop {
            if let Ok(s) = engine::read_json::<View>(&root.join("snapshot.json")) {
                app.snapshot = Some(s);
            }
            if let Ok(c) = engine::read_json::<Config>(&root.join("config.json")) {
                app.config = c;
            }
            terminal.draw(|f| app.draw(f))?;
            if !event::poll(Duration::from_millis(250))? {
                continue;
            }
            let Event::Key(key) = event::read()? else {
                continue;
            };
            if key.kind != KeyEventKind::Press {
                continue;
            }
            if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
                return Ok(());
            }
            if let Some(mut text) = app.editing.take() {
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Backspace => {
                        text.pop();
                        app.editing = Some(text);
                    }
                    KeyCode::Char(c) => {
                        text.push(c);
                        app.editing = Some(text);
                    }
                    KeyCode::Enter => {
                        if let Err(e) = app.edit(&text) {
                            app.notice = Some(format!("Invalid value: {e}"));
                        }
                    }
                    _ => app.editing = Some(text),
                }
                continue;
            }
            let action = match key.code {
                KeyCode::Char('q') => return Ok(()),
                KeyCode::Char('1') | KeyCode::Esc => {
                    app.page = 1;
                    None
                }
                KeyCode::Char('2') => {
                    app.page = 2;
                    app.selected = 0;
                    app.draft = app.config.stream.clone();
                    None
                }
                KeyCode::Char('4') => {
                    app.page = 4;
                    app.selected = 0;
                    app.management = app.config.management.clone();
                    None
                }
                KeyCode::Char('3') => {
                    app.page = 3;
                    None
                }
                KeyCode::Down if app.page == 2 || app.page == 4 => {
                    app.selected = (app.selected + 1) % app.values().len();
                    None
                }
                KeyCode::Up if app.page == 2 || app.page == 4 => {
                    app.selected = (app.selected + app.values().len() - 1) % app.values().len();
                    None
                }
                KeyCode::Down if app.page == 3 => {
                    app.scroll = app.scroll.saturating_add(1).min(100);
                    None
                }
                KeyCode::Up if app.page == 3 => {
                    app.scroll = app.scroll.saturating_sub(1);
                    None
                }
                KeyCode::Enter if app.page == 2 || app.page == 4 => {
                    app.editing = Some(app.values()[app.selected].clone());
                    None
                }
                KeyCode::Char('w') if app.page == 4 => Some(Action::ConfigureManagement {
                    management: app.management.clone(),
                }),
                KeyCode::Char('w') if app.page == 2 => Some(Action::Configure {
                    stream: app.draft.clone(),
                }),
                KeyCode::Char('s') => Some(Action::Start),
                KeyCode::Char('p') | KeyCode::Char(' ') => Some(Action::TogglePause),
                KeyCode::Char('x') => Some(Action::Stop),
                KeyCode::Char('r') => Some(Action::Reset),
                _ => None,
            };
            if let Some(action) = action {
                let configure = matches!(
                    action,
                    Action::Configure { .. } | Action::ConfigureManagement { .. }
                );
                match controller::submit(root, action) {
                    Ok(_) => {
                        app.notice = None;
                        if !configure {
                            app.page = 1;
                        }
                    }
                    Err(e) => app.notice = Some(format!("{e:#}")),
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn state_labels_keep_control_and_readiness_distinct() {
        assert!(label("PREPARING").contains("ALL RECEIVERS"));
        assert!(label("PAUSED").starts_with('Ⅱ'));
        assert!(label("RUNNING").starts_with('▶'));
    }
}
