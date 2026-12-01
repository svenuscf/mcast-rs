use anyhow::{Result, bail};
use mcast_rs::{
    agent, console, console_ui, controller, controller_ui,
    engine::{self, Manifest},
    profile::{self, Profile, Role},
    ui,
};
use std::{
    fs,
    net::{Ipv4Addr, UdpSocket},
    path::PathBuf,
};
use uuid::Uuid;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => ui::launch(Profile::default(), None),
        Some("--agent") if args.len() == 3 => {
            let role = match args[1].as_str() {
                "sender" => Role::Sender,
                "receiver" => Role::Receiver,
                _ => bail!("Agent role must be sender or receiver"),
            };
            agent::serve(role, &PathBuf::from(&args[2]))
        }
        Some("--console") if args.len() == 2 => console_ui::launch(&PathBuf::from(&args[1])),
        Some("--console-create") if args.len() == 3 => {
            console::create(&PathBuf::from(&args[1]), &PathBuf::from(&args[2]))?;
            println!("{}", args[2]);
            Ok(())
        }
        Some("--console-init") if args.len() == 2 => {
            let project = console::load(&PathBuf::from(&args[1]))?;
            console::ensure(&project, &PathBuf::from(&args[1]))?;
            println!("{}", project.state_dir.display());
            Ok(())
        }
        Some("--console-command") if args.len() == 4 => {
            let project = console::load(&PathBuf::from(&args[1]))?;
            let action = match args[3].as_str() {
                "start" => controller::Action::Start,
                "pause" => controller::Action::TogglePause,
                "stop" => controller::Action::Stop,
                "reset" => controller::Action::Reset,
                "shutdown" => controller::Action::Shutdown,
                _ => bail!("Unknown stream command"),
            };
            let mut matched = false;
            let mut errors = Vec::new();
            for stream in &project.streams {
                if args[2] == "all" || args[2] == stream.id {
                    matched = true;
                    match console::command(stream, action.clone()) {
                        Ok(id) => println!("{} {}", stream.id, id),
                        Err(e) => errors.push(format!("{}: {e:#}", stream.id)),
                    }
                }
            }
            anyhow::ensure!(matched, "Unknown stream name");
            anyhow::ensure!(errors.is_empty(), "{}", errors.join("; "));
            Ok(())
        }
        Some("--controller") if args.len() == 2 => controller_ui::launch(&PathBuf::from(&args[1])),
        Some("--controller-init") if args.len() == 2 => {
            println!(
                "{}",
                controller::ensure_worker(&PathBuf::from(&args[1]))?.display()
            );
            Ok(())
        }
        Some("--watch-agent") if args.len() == 2 => ui::watch(&PathBuf::from(&args[1])),
        Some("--controller-view") if args.len() == 2 => {
            controller_ui::attach(&PathBuf::from(&args[1]))
        }
        Some("--controller-worker") if args.len() == 2 => controller::run(&PathBuf::from(&args[1])),
        Some("--controller-command") if args.len() == 3 => {
            let action = match args[2].as_str() {
                "start" => controller::Action::Start,
                "pause" => controller::Action::TogglePause,
                "stop" => controller::Action::Stop,
                "reset" => controller::Action::Reset,
                "shutdown" => controller::Action::Shutdown,
                _ => bail!("Unknown controller command"),
            };
            println!("{}", controller::submit(&PathBuf::from(&args[1]), action)?);
            Ok(())
        }
        Some("--sender") if args.len() == 1 => ui::launch(
            Profile {
                role: Role::Sender,
                ..Profile::default()
            },
            None,
        ),
        Some("--receiver") if args.len() == 1 => ui::launch(
            Profile {
                role: Role::Receiver,
                ..Profile::default()
            },
            None,
        ),
        Some("--help" | "-h") => {
            println!(
                "mcast-rs — multicast diagnostic prototype\n\n  mcast-rs --console CONFIG  Multi-stream controller console\n  mcast-rs --console-create BASE_CONFIG FILE  Import first stream\n  mcast-rs --console-init CONFIG  Start stream controllers without traffic\n  mcast-rs --console-command CONFIG STREAM|all ACTION\n\n  mcast-rs --controller CONFIG  Coordinated control TUI\n  mcast-rs --controller-init CONFIG  Start detached controller\n  mcast-rs --controller-view DIR  Reattach controller UI\n  mcast-rs --controller-command DIR ACTION  start/pause/stop/reset/shutdown\n  mcast-rs --watch-agent DIR    Read-only managed endpoint monitor\n\n  mcast-rs                      Interactive terminal UI, Local mode\n  mcast-rs --sender             Standalone sender TUI\n  mcast-rs --receiver           Standalone receiver TUI\n  mcast-rs --interfaces         List interface names and IPv4 addresses\n  mcast-rs --profile FILE       Open TUI with a saved JSON profile\n  mcast-rs --attach RUN_DIR     Attach TUI to an existing worker/result\n  mcast-rs --smoke              100 packets on IPv4 loopback; saves evidence\n  mcast-rs --headless FILE DIR  Run a profile synchronously; create new DIR\n\nTUI: i interface, m role, e export sender session.json, o import receiver session,\ns start/resume, p/Space pause sender, f finalize receiver, x stop, r local reset, q detach.\nStart receivers before sender. Network reset requires a fresh shared session exchange.\nTiming is UNQUALIFIED; this prototype cannot issue acceptance PASS."
            );
            Ok(())
        }
        Some("--interfaces") if args.len() == 1 => {
            for (name, ip) in profile::interfaces()? {
                println!("{name}\t{ip}");
            }
            Ok(())
        }
        Some("--profile") if args.len() == 2 => {
            ui::launch(engine::read_json(&PathBuf::from(&args[1]))?, None)
        }
        Some("--attach") if args.len() == 2 => {
            ui::launch(Profile::default(), Some(PathBuf::from(&args[1])))
        }
        Some("--worker") if args.len() == 2 => {
            engine::run(&PathBuf::from(&args[1]))?;
            Ok(())
        }
        Some("--headless") if args.len() == 3 => {
            let p: Profile = engine::read_json(&PathBuf::from(&args[1]))?;
            let result = create_run(p, PathBuf::from(&args[2]))?;
            println!("{}", serde_json::to_string_pretty(&result)?);
            if result.overall == "FAIL" || result.state == "ERROR" {
                bail!("Diagnostic run failed; see saved evidence");
            }
            Ok(())
        }
        Some("--smoke") if args.len() == 1 => {
            let (interface, source) = profile::interfaces()?
                .into_iter()
                .find(|(_, ip)| *ip == Ipv4Addr::LOCALHOST)
                .ok_or_else(|| anyhow::anyhow!("No IPv4 loopback interface"))?;
            let port = UdpSocket::bind((source, 0))?.local_addr()?.port();
            let p = Profile {
                interface,
                source,
                port,
                pps: 100,
                packets: 100,
                ttl: 1,
                group: Ipv4Addr::new(239, 255, 42, 99),
                ..Profile::default()
            };
            let dir = PathBuf::from("runs").join(format!("smoke-{}", Uuid::new_v4()));
            let result = create_run(p, dir.clone())?;
            println!(
                "Evidence: {}\n{}",
                dir.display(),
                serde_json::to_string_pretty(&result)?
            );
            anyhow::ensure!(
                result.state == "FINALIZED" && result.counters.unique == 100 && result.sent == 100,
                "Local multicast smoke check failed"
            );
            Ok(())
        }
        _ => bail!("Unknown arguments; use --help"),
    }
}

fn create_run(p: Profile, dir: PathBuf) -> Result<engine::Snapshot> {
    p.validate_host()?;
    if let Some(parent) = dir.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    fs::create_dir(&dir)?;
    engine::write_json(
        &dir.join("manifest.json"),
        &Manifest {
            schema_version: 1,
            run_id: if p.role == Role::Local {
                Uuid::new_v4()
            } else {
                p.session.as_ref().unwrap().run_id
            },
            profile: p,
        },
    )?;
    engine::run(&dir)
}
