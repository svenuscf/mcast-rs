# Delivery plan and open decisions

No application implementation begins as part of this documentation milestone.
Each later stage must retain a usable small-test workflow.

## Stage 0 — Requirements and intent (current)

- Initialize an independent local Git repository.
- Document the historical customer requirement and exact acceptance semantics.
- Propose the TUI workflow, Linux/Rust platform, and protocol boundaries.
- Review open choices before selecting dependencies or encoding a wire format.

Exit: owner agrees on scope and the first implementation slice.

## Stage 1 — Local measurement core and usable TUI

- Define the versioned test header and finite-run profile schema.
- Implement a Linux sender and receiver with exact sequence accounting.
- Add a local TUI for stream configuration, start/stop, and live counters.
- Save loss evidence; verify missing first/last packets, reordering, duplicates,
  malformed packets, and pacing errors with controlled inputs.
- Label timing as unqualified until clock evidence and reconciliation exist.

Exit: a repeatable local finite test with honest delivery results. This stage
does not claim the 1,000-receiver timing acceptance target.

## Stage 2 — Distributed coordinator and multicast scenarios

- Add authenticated agents, frozen manifests, readiness, warm-up, heartbeats,
  and resumable evidence collection.
- Add multiple streams and per-stream receiver sets.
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
6. Choose a license for new work and a remote hosting destination when wanted.

These choices do not prevent drafting or reviewing this repository. They do
prevent claiming a particular deployment or performance envelope as agreed.
