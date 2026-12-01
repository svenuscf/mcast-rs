use crate::{
    console::{self, Project},
    controller::{Action, Config, View},
    controller_ui,
    endpoint_ui::{self, Form},
    engine,
};
use anyhow::{Result, bail};
use ratatui::{
    Frame,
    crossterm::event::{self, Event, KeyCode, KeyEventKind},
    layout::{Constraint, Layout},
    style::{Color, Modifier, Style},
    widgets::{Block, Borders, Paragraph, Row, Table, TableState},
};
use std::{io::IsTerminal, path::Path, time::Duration};

struct App {
    project: Project,
    views: Vec<Option<View>>,
    selected: usize,
    notice: String,
    form: Option<Form>,
    pending: Vec<(std::path::PathBuf, String, uuid::Uuid)>,
}
impl App {
    fn draw(&self, f: &mut Frame) {
        let areas = Layout::vertical([
            Constraint::Length(3),
            Constraint::Min(8),
            Constraint::Length(5),
        ])
        .split(f.area());
        f.render_widget(
            Paragraph::new(format!(
                "CONTROLLER CONSOLE · {} STREAMS · this host",
                self.project.streams.len()
            ))
            .style(
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )
            .block(Block::default().borders(Borders::ALL).title(" mcast-rs ")),
            areas[0],
        );
        if let Some(form) = &self.form {
            let mut labels = endpoint_ui::FIELDS.to_vec();
            labels.extend(["Stream name", "Multicast group", "UDP port"]);
            f.render_widget(Paragraph::new(format!("{}\n\n Receivers/settings copied from selected stream.\n Agent roots and result directories are independent.", form.lines(&labels)))
                .block(Block::default().borders(Borders::ALL).title(" ADD STREAM / SENDER ")), areas[1]);
        } else {
            let rows = self.project.streams.iter().enumerate().map(|(i, stream)| {
                let config = engine::read_json::<Config>(&stream.config).ok();
                let view = &self.views[i];
                let stale = view
                    .as_ref()
                    .is_none_or(|s| engine::now_ms().saturating_sub(s.updated_unix_ms) > 5000);
                let state = if stale {
                    "UNAVAILABLE"
                } else {
                    view.as_ref().unwrap().state.as_str()
                };
                let sent = view
                    .as_ref()
                    .and_then(|v| v.endpoints.first())
                    .and_then(|e| e.status.as_ref())
                    .map_or("—".into(), |s| s.sent.to_string());
                let gap = view.as_ref().is_some_and(|v| {
                    v.delivery == "FAIL"
                        || v.endpoints.iter().any(|e| {
                            e.status
                                .as_ref()
                                .is_some_and(|s| s.first_gap_sequence.is_some())
                        })
                });
                Row::new(vec![
                    stream.id.clone(),
                    config.as_ref().map_or("?".into(), |c| c.sender.id.clone()),
                    config.as_ref().map_or("?".into(), |c| {
                        format!("{}:{}", c.stream.group, c.stream.port)
                    }),
                    state.into(),
                    sent,
                    config
                        .as_ref()
                        .map_or("?".into(), |c| c.receivers.len().to_string()),
                ])
                .style(Style::default().fg(if gap {
                    Color::Red
                } else if stale {
                    Color::Yellow
                } else {
                    Color::Cyan
                }))
            });
            let table = Table::new(
                rows,
                [
                    Constraint::Length(13),
                    Constraint::Length(10),
                    Constraint::Min(20),
                    Constraint::Length(13),
                    Constraint::Length(9),
                    Constraint::Length(3),
                ],
            )
            .header(
                Row::new(["STREAM", "SENDER", "MULTICAST", "STATE", "SENT", "RX"])
                    .style(Style::default().add_modifier(Modifier::BOLD)),
            )
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(" STREAMS · Enter opens selected stream and endpoints "),
            )
            .row_highlight_style(Style::default().add_modifier(Modifier::REVERSED));
            f.render_stateful_widget(
                table,
                areas[1],
                &mut TableState::default().with_selected(Some(self.selected)),
            );
        }
        let selected = self
            .project
            .streams
            .get(self.selected)
            .and_then(|e| engine::read_json::<Config>(&e.config).ok());
        let controls = if self.form.is_some() {
            "Enter edit · arrows select · w Add stream · Esc cancel\nSSH host selects management; IPv4/interface select multicast."
        } else {
            "s Start selected · p Pause/resume · x Stop · r Reset · q Detach\nS Start all · X Stop all · n Add stream/sender · Enter Open · ↑/↓ Select"
        };
        f.render_widget(
            Paragraph::new(format!(
                "{controls}\nSelected sender: {}\n{}",
                selected
                    .as_ref()
                    .map_or("—".into(), |c| endpoint_ui::target(&c.sender)),
                self.notice
            )),
            areas[2],
        );
    }
}
pub fn launch(path: &Path) -> Result<()> {
    if !std::io::stdin().is_terminal() {
        bail!("Console UI needs a terminal; use --console-command for scripts");
    }
    let path = std::fs::canonicalize(path)?;
    let project = console::load(&path)?;
    std::fs::create_dir_all(&project.state_dir)?;
    let _lock = crate::agent::ProcessLock::acquire(&project.state_dir.join("console.lock"))?;
    console::ensure(&project, &path)?;
    let mut app = App {
        views: vec![None; project.streams.len()],
        project,
        selected: 0,
        notice: "Timing UNQUALIFIED. Each stream has its own readiness barrier and results.".into(),
        form: None,
        pending: Vec::new(),
    };
    loop {
        let open: Option<std::path::PathBuf> = ratatui::run(|terminal| -> Result<_> {
            loop {
                for i in (0..app.pending.len()).rev() {
                    let (root, name, id) = &app.pending[i];
                    if let Ok(receipt) = engine::read_json::<serde_json::Value>(
                        &root.join("processed").join(format!("{id}.json")),
                    ) {
                        app.notice = format!(
                            "{}: {}",
                            name,
                            receipt["result"]["Err"].as_str().unwrap_or("accepted")
                        );
                        app.pending.remove(i);
                    }
                }
                app.project = console::load(&path)?;
                app.views = app
                    .project
                    .streams
                    .iter()
                    .map(|e| console::snapshot(e).ok())
                    .collect();
                app.selected = app.selected.min(app.project.streams.len() - 1);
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
                if key.code == KeyCode::Char('c')
                    && key.modifiers.contains(event::KeyModifiers::CONTROL)
                {
                    return Ok(None);
                }
                if let Some(mut form) = app.form.take() {
                    if key.code == KeyCode::Char('w') && form.editing.is_none() {
                        let result = (|| -> Result<()> {
                            let sender = form.build_endpoint()?;
                            console::add(
                                &path,
                                app.selected,
                                &form.values[8],
                                sender,
                                form.values[9].parse()?,
                                form.values[10].parse()?,
                            )
                        })();
                        match result {
                            Ok(()) => {
                                app.notice =
                                    "Stream added; open it to edit receivers or stream settings"
                                        .into()
                            }
                            Err(e) => {
                                app.notice = format!("{e:#}");
                                app.form = Some(form);
                            }
                        }
                    } else if !form.key(key.code) {
                        app.form = Some(form);
                    }
                    continue;
                }
                let action = match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => return Ok(None),
                    KeyCode::Down => {
                        app.selected = (app.selected + 1) % app.project.streams.len();
                        None
                    }
                    KeyCode::Up => {
                        app.selected = (app.selected + app.project.streams.len() - 1)
                            % app.project.streams.len();
                        None
                    }
                    KeyCode::Enter => {
                        let c: Config =
                            engine::read_json(&app.project.streams[app.selected].config)?;
                        return Ok(Some(c.state_dir));
                    }
                    KeyCode::Char('n') => {
                        let c: Config =
                            engine::read_json(&app.project.streams[app.selected].config)?;
                        let mut form = Form::endpoint(&c.sender);
                        form.values.extend([
                            format!("stream-{}", app.project.streams.len() + 1),
                            c.stream.group.to_string(),
                            c.stream.port.saturating_add(1).to_string(),
                        ]);
                        form.selected = 8;
                        app.form = Some(form);
                        None
                    }
                    KeyCode::Char('s' | 'S') => Some(Action::Start),
                    KeyCode::Char('p') | KeyCode::Char(' ') => Some(Action::TogglePause),
                    KeyCode::Char('x' | 'X') => Some(Action::Stop),
                    KeyCode::Char('r') => Some(Action::Reset),
                    _ => None,
                };
                if let Some(action) = action {
                    let all = matches!(key.code, KeyCode::Char('S' | 'X'));
                    let mut messages = Vec::new();
                    for (i, stream) in app.project.streams.iter().enumerate() {
                        if all || i == app.selected {
                            match console::command(stream, action.clone()) {
                                Ok(id) => {
                                    let config: Config = engine::read_json(&stream.config)?;
                                    app.pending.push((config.state_dir, stream.id.clone(), id));
                                    messages.push(format!("{}: requested", stream.id));
                                }
                                Err(e) => messages.push(format!("{}: {e:#}", stream.id)),
                            }
                        }
                    }
                    app.notice = messages.join("; ");
                }
            }
        })?;
        let Some(root) = open else {
            return Ok(());
        };
        controller_ui::attach(&root)?;
    }
}
