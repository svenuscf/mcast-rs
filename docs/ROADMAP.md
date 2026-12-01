# Delivery plan and open decisions

The initial documentation milestone is committed. Stage 1 now has a local
diagnostic prototype; it does not complete the qualified Linux measurement plan.
Each later stage must retain a usable small-test workflow.

## Stage 0 — Requirements and intent (initial baseline committed)

- Initialize an independent local Git repository.
- Document the historical customer requirement and exact acceptance semantics.
- Propose the TUI workflow, Linux/Rust platform, and protocol boundaries.
- Review open choices before selecting dependencies or encoding a wire format.

Exit: owner agrees on scope and the first implementation slice.

## Stage 1 — Local measurement core and usable TUI (in progress)

Implemented: a versioned header and finite ASM profile, exact sequence bitmap,
real UDP sender/receiver, editable Ratatui interface, detached local worker,
live JSON snapshots, final delivery evidence, and loopback/PTY lifecycle checks.
Host verification covers macOS on Apple Silicon and Linux x86_64 in Docker on
clab-ubuntu. Separate Linux sender/receiver namespaces passed clean delivery and
controlled network-loss checks, with independent PCAP sequence reconciliation.
Timing and IGMP verification are explicitly unavailable. Missing ranges preserve
sequence presence by complement; there is no timestamp evidence yet.

Still required to complete this stage: kernel timestamp
capture/evidence, configurable pacing qualification, instrument drop diagnostics,
and broader receive/persistence fault testing. See README.md for prototype limits.

- Define the versioned test header and finite-run profile schema.
- Implement a Linux sender and receiver with exact sequence accounting.
- Add a local TUI for stream configuration, start/stop, and live counters.
- Save loss evidence; verify missing first/last packets, reordering, duplicates,
  malformed packets, and pacing errors with controlled inputs.
- Label timing as unqualified until clock evidence and reconciliation exist.

Exit: a repeatable local finite test with honest delivery results. This stage
does not claim the 1,000-receiver timing acceptance target.

## Stage 2 — Distributed coordinator and multicast scenarios (initial endpoint split)

Standalone sender/receiver roles and a controller workflow are implemented.
Version 0.2 adds process/SSH agent registration, a fixed expected receiver set,
readiness-gated sender release, coordinated lifecycle/reset, automatic finalization,
and complete checksummed evidence collection. Version 0.4 adds a multi-stream
console, independent sender/receiver sets, editable idle registries, measured
endpoint rates and GitHub CI. A separate three-container lab
exercises two receivers. Readiness is socket membership, not yet warm-up traffic
qualification; large-scale qualification, richer protocol scenarios, and timing
remain outstanding. See CONTROLLER.md for the supported workflow and limits.

- Add authenticated agents, frozen manifests, readiness, warm-up, heartbeats,
  and resumable evidence collection.
- Implemented in 0.4: multiple streams and per-stream receiver sets.
- Validate ASM and SSM joins in a routed lab; retain IGMP packet evidence.
- Separate emulated scale from independent physical network endpoints.

Exit: reproducible distributed delivery results and complete failure attribution
to affected endpoints, without claiming an unproven root cause.

## Stage 3 — Qualified timing

- Capture kernel timestamps with recorded receiver clock qualification.
- Implement interval-based spread bounds and offline full reconciliation.
- Verify clock steps, missing timestamps, uncertainty near 10 ms, and known
  cross-receiver delay against an independent reference.
- Add supported hardware timestamps where their measurement boundary is useful.

Exit: evidence-backed timing verdicts for every expected packet.

## Stage 4 — Baseline scale qualification

- Agree on PPS, payload, topology, clock infrastructure, and pacing tolerance.
- Benchmark acquisition, telemetry overhead, collection, storage, and reconciliation.
- Exercise 1,000,000 packets and 1,000 receivers with retained topology evidence.
- Inject one-packet loss and individual timing violations; verify exact detection.

Exit: published supported envelope and the baseline acceptance cases passing.
Scale is a measured release gate, not a consequence of choosing Rust.

## Later candidates

IPv6/MLD, larger source lists, burst/ramp traffic, scheduled failover experiments,
raw IGMP host emulation, alternative high-rate I/O backends, and a browser UI may
be considered after correctness and instrument limits are established.

## Owner decisions before implementation

1. Confirm the working name `mcast-rs` and the first Linux deployment environment.
2. Choose the intended PPS range, payload range, and pacing tolerance. One million
   packets is a test length, not a throughput target.
3. Describe the planned 1,000-receiver topology: physical hosts, namespaces,
   sites, interfaces, and distribution across multicast groups.
4. Confirm the acceptance boundary: kernel receipt initially, or NIC receipt
   required from the beginning; identify available PTP and timestamp hardware.
5. Set the drain deadline and acceptable evidence collection/finalization time.
6. Choose a license for new work. The owner selected public GitHub hosting at
   `svenuscf/mcast-rs`.

These choices do not prevent drafting or reviewing this repository. They do
prevent claiming a particular deployment or performance envelope as agreed.
