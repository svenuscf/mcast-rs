use super::{App, FIELDS, View, health, transport};
use crate::profile::{Profile, Role};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};

fn role_title(role: Role) -> (&'static str, Color) {
    match role {
        Role::Sender => ("SENDER  →  MULTICAST", Color::Cyan),
        Role::Receiver => ("RECEIVER  ←  MULTICAST", Color::Magenta),
        Role::Local => ("LOCAL TEST  ↔  MULTICAST", Color::Blue),
    }
}

fn number(n: u64) -> String {
    let text = n.to_string();
    let mut output = String::new();
    for (i, c) in text.chars().enumerate() {
        if i > 0 && (text.len() - i).is_multiple_of(3) {
            output.push(',');
        }
        output.push(c);
    }
    output
}

fn source(p: &Profile) -> String {
    match p.role {
        Role::Sender => format!("{} / {}  →  group", p.interface, p.source),
        Role::Receiver => format!(
            "{} / {}  ←  {}",
            p.interface,
            p.source,
            p.session
                .as_ref()
                .map_or("source not set".into(), |s| s.sender_source.to_string())
        ),
        Role::Local => format!("{} / {}  ·  same-host test", p.interface, p.source),
    }
}

fn controls(app: &App) -> &'static str {
    if app.controlled() {
        return "Controller managed   ·   1 Live   3 Details   q Detach";
    }
    if app.view == View::Live
        && app.profile.role != Role::Local
        && app.snapshot.as_ref().is_some_and(|s| s.finished())
    {
        return "2 Setup: new shared session     3 Details     q Detach";
    }
    match app.view {
        View::Setup => match app.profile.role {
            Role::Receiver => {
                "i Interface   o Load session   v Validate   w Save   l Load   m Role"
            }
            Role::Sender => "↑/↓ Select   Enter Edit   i Interface   e Export session   v Validate",
            Role::Local => "↑/↓ Select   Enter Edit   i Interface   v Validate   m Role",
        },
        View::Details => "↑/↓ Scroll   Esc Back   q Detach",
        View::Help => "Esc Back   q Detach",
        View::Live => match app.profile.role {
            Role::Sender => "▶ s Start / resume     Ⅱ p Pause     ■ x Stop     q Detach",
            Role::Receiver => "▶ s Listen     f Finish     ■ x Stop     q Detach",
            Role::Local => "▶ s Start     Ⅱ p Pause     ■ x Stop     ↺ r Reset     q Detach",
        },
    }
}

pub(super) fn draw(app: &App, f: &mut Frame) {
    let rows = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(3),
        Constraint::Min(4),
        Constraint::Length(3),
    ])
    .split(f.area());
    let (title, accent) = role_title(app.profile.role);
    let header = Style::default()
        .fg(if app.profile.role == Role::Sender {
            Color::Black
        } else {
            Color::White
        })
        .bg(accent)
        .add_modifier(Modifier::BOLD);
    f.render_widget(
        Paragraph::new(title)
            .alignment(Alignment::Center)
            .style(header)
            .block(Block::default().borders(Borders::ALL).title(" mcast-rs ")),
        rows[0],
    );
    let p = &app.profile;
    f.render_widget(
        Paragraph::new(vec![
            Line::from(format!(
                " {}:{}    {}",
                p.group,
                p.port,
                if p.interface.is_empty() {
                    "interface not selected".into()
                } else {
                    source(p)
                }
            )),
            Line::from(format!(
                " {} packets  ·  {} B payload{}",
                number(p.packets),
                p.payload_bytes,
                if p.role == Role::Receiver {
                    String::new()
                } else {
                    format!("  ·  {} PPS target", number(p.pps as u64))
                }
            )),
        ])
        .wrap(Wrap { trim: false }),
        rows[1],
    );
    match app.view {
        View::Live => live(app, f, rows[2], accent),
        View::Setup => setup(app, f, rows[2]),
        View::Details => details(app, f, rows[2]),
        View::Help => help(app, f, rows[2]),
    }
    let nav = match app.view {
        View::Live => "[1 Live]   2 Setup   3 Details   ? Help   ·   Timing unqualified",
        View::Setup => "1 Live   [2 Setup]   3 Details   ? Help",
        View::Details => "1 Live   2 Setup   [3 Details]   ? Help",
        View::Help => "1 Live   2 Setup   3 Details   [? Help]",
    };
    f.render_widget(
        Paragraph::new(vec![
            Line::from(Span::styled(
                controls(app),
                Style::default().add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(nav, Style::default().fg(Color::DarkGray))),
            Line::from(Span::styled(&app.message, Style::default().fg(Color::Gray))),
        ]),
        rows[3],
    );
}

fn state(app: &App) -> &'static str {
    let Some(s) = &app.snapshot else {
        return "■ READY";
    };
    match s.state.as_str() {
        "RUNNING" if s.role == Role::Sender => "▶ SENDING",
        "RUNNING" => "▶ SENDING / RECEIVING",
        "LISTENING" if s.counters.unique == 0 => "▶ LISTENING",
        "LISTENING" => "▶ RECEIVING",
        "PAUSED" => "Ⅱ PAUSED",
        "DRAINING" => "■ DRAINING",
        "FINALIZED" => "■ COMPLETE",
        "ABORTED" => "■ STOPPED",
        "ERROR" => "■ ERROR",
        _ => "■ PREPARING",
    }
}

fn live(app: &App, f: &mut Frame, area: Rect, accent: Color) {
    let mut lines = vec![
        Line::from(Span::styled(
            state(app),
            Style::default().add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
    ];
    let mut style = Style::default();
    if let Some(s) = &app.snapshot {
        let (label, fg, bg) = health(s);
        style = Style::default().fg(fg).bg(bg);
        if s.role == Role::Sender {
            lines.extend([
                Line::from(format!(
                    "{} / {} packets sent",
                    number(s.sent),
                    number(s.expected_packets)
                )),
                Line::from(format!(
                    "{:.0} PPS   ·   {:.1}s elapsed",
                    app.tx_pps, s.elapsed_secs
                )),
                Line::from(""),
                Line::from("Delivery is measured at the receiver."),
            ]);
            if !s.errors.is_empty() {
                lines.push(Line::from("SEND ERROR — see Details"));
            }
        } else {
            lines.push(Line::from(Span::styled(
                label,
                Style::default().add_modifier(Modifier::BOLD),
            )));
            lines.push(Line::from(""));
            lines.push(Line::from(format!(
                "{} / {} packets received",
                number(s.counters.unique),
                number(s.expected_packets)
            )));
            let gaps = if s.state == "FINALIZED" {
                format!(
                    "Missing: {}",
                    number(s.expected_packets.saturating_sub(s.counters.unique))
                )
            } else {
                format!("Gaps now: {}", number(s.provisional_gaps))
            };
            lines.push(Line::from(format!("{:.0} PPS   ·   {}", app.rx_pps, gaps)));
            if s.role == Role::Local {
                lines.push(Line::from(format!("{} packets sent", number(s.sent))));
            }
            if let Some(first) = s.first_gap_sequence {
                lines.push(Line::from(format!(
                    "First gap: #{} · warning retained",
                    number(first)
                )));
            }
        }
        if s.finished() && s.role != Role::Local {
            lines.push(Line::from(""));
            lines.push(Line::from(
                "Session closed · use a fresh shared session in Setup.",
            ));
        }
    } else {
        lines.push(Line::from("No active run."));
        lines.push(Line::from(""));
        lines.push(Line::from(if app.controlled() {
            "Waiting for the controller to prepare this endpoint."
        } else if app.profile.interface.is_empty() {
            "Choose an interface in 2 Setup."
        } else if app.profile.role != Role::Local && app.profile.session.is_none() {
            "Load or export a session in 2 Setup."
        } else if app.profile.role == Role::Receiver {
            "Press s to listen. Start the sender afterward."
        } else {
            "Press s to start."
        }));
    }
    let padding = area.height.saturating_sub(2 + lines.len() as u16) / 2;
    let mut centered = vec![Line::from(""); padding as usize];
    centered.extend(lines);
    let title = if app.profile.role == Role::Sender {
        " TRANSMIT "
    } else {
        " RECEPTION "
    };
    f.render_widget(
        Paragraph::new(centered)
            .alignment(Alignment::Center)
            .style(style)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(if app.snapshot.is_none() {
                        Style::default().fg(accent)
                    } else {
                        style
                    })
                    .title(title),
            ),
        area,
    );
}

fn setup(app: &App, f: &mut Frame, area: Rect) {
    let fields: &[usize] = if app.profile.role == Role::Receiver {
        &[2]
    } else {
        &[0, 1, 2, 3, 4, 5, 6, 7]
    };
    let mut lines = Vec::new();
    for &i in fields {
        let selected = i == app.selected;
        let value = if selected {
            app.editing
                .as_ref()
                .map_or_else(|| app.value(i), |text| format!("{text}▏"))
        } else {
            app.value(i)
        };
        lines.push(Line::from(Span::styled(
            format!(
                " {} {:22} {}",
                if selected { ">" } else { " " },
                FIELDS[i],
                value
            ),
            if selected {
                Style::default().fg(Color::Yellow)
            } else {
                Style::default()
            },
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(match app.profile.role {
        Role::Sender => " e exports a fresh session.json for your receivers.",
        Role::Receiver => " o imports session.json; shared stream settings are read only.",
        Role::Local => " Local mode sends and receives on this host.",
    }));
    lines.push(Line::from(
        " w Save profile   l Load profile   m Change role",
    ));
    f.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: false }).block(
            Block::default()
                .borders(Borders::ALL)
                .title(if app.active() || app.controlled() {
                    " SETUP — locked during run "
                } else {
                    " SETUP "
                }),
        ),
        area,
    );
}

fn details(app: &App, f: &mut Frame, area: Rect) {
    let mut lines = vec![
        "IPv4 ASM · IGMP system default, unverified".into(),
        "Timing UNQUALIFIED · PIM is external to this application".into(),
        "Payload includes test header · path MTU assumption: 1500".into(),
        format!(
            "Session: {}",
            app.profile
                .session
                .as_ref()
                .map_or("local".into(), |s| s.run_id.to_string())
        ),
        String::new(),
    ];
    if let Some(s) = &app.snapshot {
        lines.extend([
            format!("Run: {}", s.run_id),
            format!("State: {}", transport(s)),
            format!("Scope: {}", s.scope),
        ]);
        if s.role != Role::Receiver {
            lines.extend([
                format!("Sent: {}", number(s.sent)),
                format!("Max send lateness: {} us", s.max_send_lateness_us),
                format!("Pauses: {}", s.pause_count),
            ]);
        }
        if s.role != Role::Sender {
            lines.extend([
                format!("Unique received: {}", number(s.counters.unique)),
                format!(
                    "Duplicates: {}   Reordered: {}",
                    s.counters.duplicates, s.counters.reordered
                ),
                format!(
                    "Malformed: {}   Foreign: {}   Invalid sequence: {}",
                    s.malformed, s.foreign, s.counters.invalid_sequence
                ),
                format!(
                    "First gap: {}",
                    s.first_gap_sequence
                        .map_or("none".into(), |n| format!("#{n}"))
                ),
                format!(
                    "Missing ranges (first 8): {:?}",
                    &s.missing_ranges[..s.missing_ranges.len().min(8)]
                ),
            ]);
        }
        lines.extend([
            format!("Delivery: {}   Timing: {}", s.delivery, s.timing),
            format!("Overall: {}", s.overall),
            format!(
                "Stop reason: {}",
                s.stop_reason.as_deref().unwrap_or("none")
            ),
            format!(
                "Evidence: {}",
                app.run_dir
                    .as_ref()
                    .map_or(String::new(), |p| p.display().to_string())
            ),
        ]);
        lines.extend(s.errors.iter().cloned());
    } else {
        lines.push("No active run.".into());
    }
    lines.extend([String::new(), app.message.clone()]);
    f.render_widget(
        Paragraph::new(lines.join("\n"))
            .wrap(Wrap { trim: false })
            .scroll((app.detail_scroll, 0))
            .block(Block::default().borders(Borders::ALL).title(" DETAILS ")),
        area,
    );
}

fn help(app: &App, f: &mut Frame, area: Rect) {
    let role_help = match app.profile.role {
        Role::Sender => {
            "s  Start / resume sending\np / Space  Pause / resume; sequence stays continuous\nx  Stop\nSetup: e exports session.json; start receivers first."
        }
        Role::Receiver => {
            "s  Join the group and listen\nf  Finalize after the sender is done, including missing packets\nx  Stop / abort; retain the reception history\nSetup: o loads session.json; i selects this host's interface."
        }
        Role::Local => {
            "s  Start / resume local test\np / Space  Pause / resume without resetting sequence\nx  Stop    r  Reset to sequence 1 with a new run ID\nSetup: edit parameters, then validate with v."
        }
    };
    let text = format!(
        "{role_help}\n\n1 Live    2 Setup    3 Details    ? Help\nEsc returns to Live. q / Ctrl-C detaches; workers continue.\nGreen/red reception history survives pause, stop and reattachment.\nNetwork resets require a fresh shared session on both endpoints."
    );
    f.render_widget(
        Paragraph::new(text)
            .wrap(Wrap { trim: false })
            .block(Block::default().borders(Borders::ALL).title(" HELP ")),
        area,
    );
}
