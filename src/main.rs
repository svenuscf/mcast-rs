use anyhow::{Result, bail};
use mcast_rs::{
    engine::{self, Manifest},
    profile::{self, Profile},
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
        Some("--help" | "-h") => {
            println!(
                "mcast-rs — local multicast diagnostic prototype\n\n  mcast-rs                      Interactive terminal UI\n  mcast-rs --interfaces         List interface names and IPv4 addresses\n  mcast-rs --profile FILE       Open TUI with a saved JSON profile\n  mcast-rs --attach RUN_DIR     Attach TUI to an existing worker/result\n  mcast-rs --smoke              100 packets on IPv4 loopback; saves evidence\n  mcast-rs --headless FILE DIR  Run a profile synchronously; create new DIR\n\nTUI: Enter edit, i interface, v validate, s start/resume, p/Space pause/resume,\nx stop, r reset to sequence 1, q detach. Green/red sequence history stays latched.\nTiming is UNQUALIFIED; this prototype cannot issue acceptance PASS."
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
            run_id: Uuid::new_v4(),
            profile: p,
        },
    )?;
    engine::run(&dir)
}
