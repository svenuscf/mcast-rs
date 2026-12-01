# mcast-rs

A Rust multicast test instrument with an interactive terminal UI, continuing
[Chun Fung Wong's original Java multicast tester](https://github.com/svenuscf/mcast).

[![CI](https://github.com/svenuscf/mcast-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/svenuscf/mcast-rs/actions/workflows/ci.yml)

**Status: multi-stream diagnostic prototype (0.4).** Arrival timestamps, clock
qualification, the 1,000-receiver scale gate and 10 ms acceptance remain future
work. Complete delivery alone never produces an acceptance PASS.

The [multi-stream console](docs/CONSOLE.md) manages named streams, each with its
own sender, receivers, sequence space and preserved results. Open a stream and
press **5 Endpoints** to see CONTROL / SENDER / RECEIVER roles, management
locations, endpoint states, packet counts and measured PPS. Add, edit or remove
receivers between tests; the registry is frozen during each test.

The [controller workflow](docs/CONTROLLER.md) retains readiness-gated Start,
Pause/Stop/Reset, automatic tail-loss finalization, checksummed result collection,
optional DSCP and management traffic pacing. Standalone modes remain available.
GitHub [CI](docs/CI.md) exercises code quality, real multicast sockets, terminal
controls, receiver changes and concurrent sender streams.

## Try the console on a Linux Docker host

```sh
docker build -t mcast-rs:controller .
python3 scripts/controller_lab.py setup
python3 scripts/stage_console_lab.py
lab-state/controller-lab/bin/mcast-rs --console lab-state/controller-lab/console.json
```

This creates an isolated software bridge, two senders, two receivers and one
spare receiver. No multicast is generated until **s** starts the selected stream
or **S** starts all streams. **Enter** opens the selected stream; **5** opens its
endpoint list. **n** adds a stream/sender from the selected stream's template.
Each stream requires a distinct UDP port in the current socket implementation.

For real hosts, edit [the SSH example](examples/controller.ssh.json), install the
same binary version on each endpoint, then import it with `--console-create`.
See the console guide for the exact role states, configuration and scope.

## Why this exists

The original tool addressed a financial customer's requirement: transport
1,000,000 multicast packets to 1,000 receivers, with no receiver losing even one
packet and with the arrival spread of each packet across receivers within 10 ms.

The modern implementation preserves the same intent: generate known multicast
traffic, measure what actually arrives, and make every failure visible. The
historical requirement motivates this project; it is not a claim that the Java
implementation measured cross-receiver timing.

## Try the prototype

Install a current stable [Rust toolchain](https://rust-lang.org/install), then:

```sh
cargo run --locked
```

The TUI opens in **1 Live**, with a prominent SENDER or RECEIVER heading and only
the counters and controls relevant to that role. **2 Setup** contains editable
parameters; **3 Details** contains protocol status, full counters and saved-run
information; **? Help** explains controls. The default view fits an 80×24 terminal.

In Setup, press **i** to select an interface/address explicitly. Use the arrow
keys to select a field and **Enter** to edit it. Press **v** to validate and **s**
to start and return to Live. No multicast traffic is generated until you start a run. Choosing a
physical interface sends real multicast onto that network; choose loopback for
a host-only check.

- **p / Space:** pause/resume sending; reception continues and sequence numbers
  continue from where they left off. **s** also resumes a paused run.
- **x:** stop/abort and preserve partial results.
- **r:** reset and immediately restart at sequence 1. The worker creates a fresh
  run ID and result directory, preserving the previous run's evidence. The TUI
  follows the new run automatically, including after detaching and reattaching.
- **q / Ctrl-C:** detach the TUI; the separate worker continues the finite run.
- **w / l:** save/load `profile.json` in the current directory.
- **1 / 2 / 3 / ?:** Live / Setup / Details / Help. Esc returns to Live.

The prototype supports one finite IPv4 ASM stream in Local, Sender, or Receiver
mode. Local mode uses one same-host receiver with multicast loopback enabled;
network modes run independently on different endpoints using a shared session.
It provides exact unique/duplicate and
reordering counts, provisional gaps, live PPS, missing sequence ranges, and
automatic JSON evidence under `runs/`. Configuration is locked during a run.
The receiver deliberately uses an exclusive UDP port; a port conflict is an
explicit error. The TUI currently assumes a reasonably sized terminal; a small
terminal may clip detail.

The large live-results panel turns **green** after packets arrive without a
sequence gap and **red** when a gap is observed. Red is latched by the receiver,
so a brief gap cannot disappear between display refreshes. Both colors survive
pause, stop, completion, and reattachment; only a new/reset run starts a fresh
history. Reset does not erase old results. A gap that is later filled by a
reordered packet keeps the red warning while the final missing count can be zero.
Green means no gaps observed, not a qualified timing/acceptance PASS. Before any
traffic the panel is neutral; worker unavailability is shown separately.

Transport state is independent: **▶ sending/receiving**, **Ⅱ paused**, and
**■ stopped**. A deliberate pause does not generate a loss alarm. Sequence IDs
remain continuous on resume; paused time does not cause a catch-up burst.

List interfaces or run the host-only 100-packet smoke check:

```sh
cargo run --locked -- --interfaces
cargo run --locked -- --smoke
```

Reopen a live run or its completed result using the directory displayed by the UI:

```sh
cargo run --locked -- --attach runs/RUN_ID
```

Opening a network profile whose session already exists automatically restores
that session. Start reattaches instead of attempting to overwrite its directory.
A completed session needs a fresh shared session for another test. In the Docker
lab, run `python3 scripts/docker_lab.py prepare` after both endpoints finish,
then reopen the two ready profiles.

A saved profile can also be opened with `--profile profile.json`, or executed
synchronously with `--headless profile.json runs/NEW_DIRECTORY`. Headless mode
is useful for checks; normal operation uses the TUI. Run directories contain a
frozen `manifest.json`, atomically published `snapshot.json`, and final
`result.json`. UI-started runs also retain `worker.log`. Artifacts are ignored by
Git. A stale snapshot indicates an unavailable worker and is never a pass.
Reset runs are linked by `next_run.json`; the original run's `result.json` remains
available, and attaching to its directory follows the successor. The original
worker log continues to cover resets made by that worker.

For separate endpoints, see [the network lab guide](docs/NETWORK-LAB.md). In the
Setup view, **m** cycles roles, **e** exports a sender session, **o** imports it on a
receiver, and **f** finalizes a receiver after the sender has finished. Network
reset in standalone mode requires a fresh session exchange; the controller
automates that exchange and reset across managed endpoints.

**Limits:** timing is always UNQUALIFIED. Complete diagnostic delivery produces
overall INCONCLUSIVE, never acceptance PASS. This prototype does not implement
SSM, verified IGMP versions, PIM validation, kernel/hardware arrival timestamps,
warm-up qualification, continuous traffic, multiple streams, or coordinated
remote agents. Standalone sender/receiver operation is manually coordinated.
IGMP is the host's system default and unverified. Packet payloads are capped at
1472 bytes under a declared 1500-byte path-MTU assumption; path MTU is not probed.
Rates are best effort, with bounded late-send behavior and no catch-up burst.
No throughput envelope has been qualified. Live counters and saved evidence are
diagnostics, not proof of a particular routing protocol or the original customer target.

## Intended full operator experience

Open a terminal UI, define streams, select interfaces and receiver memberships,
check readiness, and start a finite acceptance run or a continuous diagnostic run.
Watch stream and receiver statistics live, then inspect exact missing sequences,
timing violations, and measurement limitations in a saved report.

The interaction takes inspiration from Cisco TRex's stream-oriented console and
TUI. This is an independent multicast measurement project, with no TRex
compatibility or performance claim.

The full system will have three roles:

- **Sender:** generates paced, sequence-numbered IPv4 UDP multicast streams.
- **Receiver agent:** joins groups and records delivery and arrival timestamps.
- **Coordinator with TUI:** configures runs, tracks the expected receiver set,
  displays live summaries, and reconciles evidence into final verdicts.

A standalone sender/receiver workflow will remain available for quick diagnosis.
The measurement engine must keep running if the TUI disconnects.

## Acceptance target

For the baseline profile, every expected receiver must receive each sequence in
the 1,000,000-packet range. For each sequence, the difference between the earliest
and latest first valid arrival across all 1,000 receivers must be at most 10 ms,
including the declared measurement uncertainty.

The baseline is **1,000,000 packets total, not 1,000,000 packets per second**.
PPS and payload size remain configurable. With multiple streams, each stream has
its own count and expected receiver set; the total is their explicit sum.

Results distinguish delivery failure, timing failure, incomplete measurement,
and an operator-aborted run. A green traffic indicator is never a final pass.

## Scope and platform

Linux is the intended qualified measurement platform because it exposes kernel
receive timestamps and optional NIC hardware timestamps. The local diagnostic
prototype also runs on macOS. Rust is the implementation language, using
Ratatui/Crossterm, socket2, and explicit interface/address selection. Dependency
versions are retained in Cargo.lock. Rust 1.88 is the declared minimum; the
initial checks used Rust 1.100.1 on an Apple Silicon Mac, not an MSRV test.

Initial scope includes IPv4, ASM and SSM memberships, finite and continuous
streams, multiple streams, live statistics, exact loss accounting, and saved
evidence. PIM-SM/PIM-SSM are network-under-test scenarios, not router protocols
implemented by this application. IGMP behavior is mediated by the host kernel.

## Documents

- [Intent](docs/INTENT.md): customer problem, principles, and non-goals.
- [Requirements](docs/REQUIREMENTS.md): normative behavior and acceptance cases.
- [Design direction](docs/DESIGN.md): proposed Rust architecture and TUI workflow.
- [Delivery plan](docs/ROADMAP.md): staged implementation and unresolved choices.
- [Technical references](docs/REFERENCES.md): primary sources behind the draft.
- [Prototype protocol](docs/PROTOCOL.md): wire format and current evidence scope.
- [Separate endpoints and Docker lab](docs/NETWORK-LAB.md): sender/receiver workflow.

## Verification

```sh
cargo fmt --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked
python3 scripts/check_local_prototype.py
```

On the Linux Docker lab host, `python3 scripts/check_network_ui.py` additionally
checks Start and completed-session reopening through both network TUIs.

The Python lifecycle check uses a real Unix PTY and real loopback multicast to
edit a TUI field, start traffic, pause/resume across detach/reattach, reset into a
fresh run, and abort. It requires local
UDP permissions. Unit tests cover malformed headers, profile rejection, sequence
boundaries, duplicates, reordering, and loss at either end of a stream.

## Provenance and licensing

The historical program is credited above. This repository contains newly written
Rust code and documentation and does not copy the Java source. Licensing for new
work is an open owner decision; no license is assumed for the historical code.
