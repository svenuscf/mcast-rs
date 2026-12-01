# Requirements draft

Version: 0.1. Status: proposed for owner review, 1 December 2026.

MUST indicates required behavior for the relevant delivery stage. SHOULD permits
a documented alternative. Features are staged in ROADMAP.md; this document does
not imply they already exist.

## 1. Test definition

- **CFG-01:** A versioned profile MUST define named streams and a fixed expected
  receiver set for each stream. Each receiver has a stable unique identity;
  duplicate identities MUST be rejected.
- **CFG-02:** Each stream MUST specify group, UDP destination port, transmit
  interface, source IPv4 address, IPv4 TTL, UDP payload bytes, target PPS,
  finite packet count or continuous mode, and receiver membership mode.
- **CFG-03:** Interface selection MUST identify the actual interface and source
  address in use. There MUST be no silent fallback to another interface.
- **CFG-04:** IPv4 multicast groups MUST be validated. TTL MUST be 1–255 for
  network tests; PPS MUST be positive. Port values MUST be 1–65535 with any
  privilege requirement surfaced before arming. The default port is 5000.
- **CFG-05:** Payload size means all UDP payload bytes, including the test header.
  The minimum is the versioned header size; the IPv4 UDP maximum is 65,507 bytes
  without IP options. The profile MUST distinguish payload rate from any
  estimated IP or Ethernet rate and state overhead assumptions.
- **CFG-06:** The default profile MUST avoid IP fragmentation. Preflight MUST
  validate the local MTU and require an explicit path-MTU assumption; it MUST
  not claim to discover the multicast tree's minimum MTU automatically.
  Explicit fragmentation experiments MAY be added as a separate mode.
- **CFG-07:** Profiles MUST be editable, validated, saved, and loaded through the
  TUI. Unknown schema versions and invalid combinations MUST produce actionable
  errors rather than silently changing requested values.
- **CFG-08:** Defaults SHOULD retain the original group 239.10.10.1, port 5000,
  TTL 15, payload 256 bytes, and 10 PPS. The interface MUST be chosen explicitly.
  The baseline acceptance profile MUST specify 1,000,000 packets on one stream,
  1,000 expected receivers, zero missing packets, and a 10 ms arrival-spread limit.
  Those low-rate defaults are convenience values, not a performance target.

## 2. Multicast membership and network scenarios

- **MC-01:** IPv4 ASM membership MUST support joining G on an explicit interface.
- **MC-02:** IPv4 SSM membership MUST support joining (S,G) with an explicit
  source filter. Standard SSM profiles MUST use 232.0.0.0/8 and require a source.
  IGMPv2-only profiles MUST reject SSM membership.
- **MC-03:** A profile MUST distinguish requested IGMP policy (system default,
  v2 compatibility, or v3 required) from observed wire behavior. Version is not
  a per-stream UDP socket setting. Unsupported or unverified protocol claims
  MUST be shown explicitly.
- **MC-04:** The program MUST inspect relevant host capabilities and settings.
  If a policy requires changing interface or network-namespace IGMP settings,
  it MUST show the scope and require an explicit privileged operation. Normal
  traffic runs MUST NOT silently change host-wide networking settings.
- **MC-05:** An IGMPv3-required scenario MUST use packet evidence to establish
  the required membership reports; a sysctl value alone is insufficient. Host
  compatibility behavior can respond to older queriers. An unverifiable required
  policy MUST block scenario qualification or mark it incomplete.
- **MC-06:** PIM-SM/ASM and PIM-SSM MUST be scenario metadata and external network
  prerequisites. The UI MUST NOT imply it enables PIM on routers. Observed data
  delivery alone MUST NOT be presented as proof of a particular routing protocol.
- **MC-07:** Receiver readiness MUST distinguish a successful socket membership
  request from warm-up traffic actually received. Membership and routing
  convergence time MUST be recorded separately from measured traffic.

## 3. Packet identity and generation

- **TX-01:** A versioned binary header MUST include a protocol identifier,
  header version/length, run ID, stream ID, and unsigned 64-bit sequence number.
  Byte order and field widths MUST be documented before implementation.
- **TX-02:** A finite stream MUST use the exact range 1..N. The immutable run
  manifest MUST communicate N independently of the multicast stream, allowing
  loss of the first packet, last packet, or entire stream to be detected.
- **TX-03:** Warm-up traffic MUST be distinguishable from measured traffic and
  MUST NOT contribute to acceptance counters.
- **TX-04:** The sender MUST record requested and achieved PPS, successful socket
  sends, send errors, and pacing deviations. Socket-send success MUST NOT be
  described as proof of on-wire transmission. Pacing tolerance MUST be declared
  in the profile; a run outside it cannot pass the offered-load requirement.
- **TX-05:** Pacing MUST use monotonic deadlines and a documented late-deadline
  policy. The engine MUST NOT emit an unbounded catch-up burst after a stall.
- **TX-06:** Multiple streams MUST have independent counts, sequence spaces,
  rates, and receiver assignments. Aggregate resource and bandwidth estimates
  MUST be shown before a run.

## 4. Exact receiver accounting

- **RX-01:** Each receiver MUST record presence of every expected sequence per
  stream and the first valid receive timestamp for each sequence.
- **RX-02:** Unique packets, duplicate packets, reordered packets, malformed
  packets, and packets from unexpected sources/runs MUST be counted separately.
  Duplicates MUST NOT fill unrelated gaps or inflate unique delivery.
- **RX-03:** Gaps MUST be provisional until a declared deadline. An out-of-order
  packet received before that deadline MUST fill its gap. Final missing ranges
  MUST be derived from the complete expected sequence set.
- **RX-04:** Finalization MUST use an explicit end-of-run notification and a
  profile-defined receive/drain deadline. Late packets MUST be recorded without
  silently rewriting a finalized verdict. Sender/coordinator failure MUST NOT
  cause a receiver to infer an arbitrary successful end.
- **RX-05:** A missing packet at the selected measurement boundary MUST fail
  delivery. Socket-drop and NIC counters SHOULD provide context when available;
  unavailable counters MUST be labeled. Attribution MUST remain separate from
  the observed delivery outcome.
- **RX-06:** No data-path retransmission, forward error correction, or repair is
  permitted in acceptance mode. Retrying a result upload is permitted.

## 5. Time measurement

- **TIME-01:** Arrival spread is calculated separately for every (run, stream,
  sequence) across its complete expected receiver set. Averages, percentiles,
  sampled probes, and stream completion times MUST NOT replace this comparison.
- **TIME-02:** All compared timestamps MUST refer to a declared comparable
  measurement boundary and common timescale. Kernel software, NIC hardware, and
  application receipt MUST be separately identified. Application timestamps are
  diagnostic unless their uncertainty is established for the selected test.
- **TIME-03:** Linux kernel receive timestamping is the initial measurement
  backend. Hardware timestamp support MUST be capability-tested for ordinary
  test UDP packets, not inferred merely from support for PTP event timestamps.
- **TIME-04:** Timing qualification MUST retain synchronization status, clock
  domain, timestamp source, clock mapping, and a defensible error bound for the
  run. A single observed clock-offset sample is not an error bound. PTP is the
  preferred initial synchronization method; its use alone does not prove accuracy.
- **TIME-05:** For receiver i and sequence s, construct an arrival interval
  [L(i,s), U(i,s)] covering timestamp, clock alignment, and mapping uncertainty.
  With every receiver present, the spread bounds are:

  - lower = max(0, max_i L(i,s) - min_i U(i,s));
  - upper = max_i U(i,s) - min_i L(i,s).

  Timing passes only if upper <= 10 ms for every sequence. Any lower > 10 ms
  proves a timing failure. Overlapping the threshold without proof either way
  is inconclusive. The configured limit may differ from the baseline 10 ms.
- **TIME-06:** Clock steps, lost synchronization, missing timestamps, and
  unbounded mapping error MUST prevent a timing pass for affected evidence.
  Loss accounting SHOULD remain usable when time qualification fails.
- **TIME-07:** Sender synchronization is not required for receiver-to-receiver
  spread. Any optional sender-to-receiver latency metric MUST declare its own
  transmit boundary and synchronization requirements.

## 6. Coordination and lifecycle

- **RUN-01:** States MUST include draft, preflight, armed, running, draining,
  collecting, and finalized, with explicit abort handling.
- **RUN-02:** Before arming, all expected agents MUST acknowledge the same
  manifest digest, memberships, resource budget, and required capabilities.
  Receiver membership of the test MUST be frozen for the measured run.
- **RUN-03:** Starting measured traffic MUST follow a readiness barrier.
  Unsupported timestamp requirements or insufficient storage MUST block arming.
- **RUN-04:** Heartbeats and result upload MUST use a reliable control channel
  independent of test multicast. Control messages MUST be authenticated and
  associated with the run and agent identities. Non-loopback operation MUST
  provide transport confidentiality and peer authentication.
- **RUN-05:** A disconnected agent MUST retain evidence locally where possible.
  Result uploads MUST be resumable and idempotent. Missing, partial, conflicting,
  or corrupt evidence MUST prevent a pass.
- **RUN-06:** Configuration is immutable once armed. Edits apply to a new run.
  Stop/abort MUST preserve partial evidence and MUST NOT report a completed pass.
  TUI disconnect MUST NOT stop traffic or destroy evidence.
- **RUN-07:** Pause MUST suspend sending while keeping the receiver active and
  preserving sequence state and reception history. Resume MUST continue at the
  next sequence without a catch-up burst. Reset MUST restart at sequence 1 in a
  new run ID, preserve the previous partial evidence, and reject delayed packets
  from the previous run. Reset MUST NOT require a manual stop/start cycle.

## 7. Interactive TUI

- **UI-01:** The TUI MUST be the primary human interface. Routine configuration,
  validation, start, stop, inspection, profile save/load, and result export MUST
  be possible without typing shell commands.
- **UI-02:** The overview MUST show run state, active streams, ready/expected
  receivers, transmit PPS, receive PPS range, unique delivery, provisional gaps,
  confirmed failures, clock health, and evidence collection progress.
- **UI-03:** The stream view MUST expose configured group/source/port/interface,
  ASM/SSM, requested/verified IGMP behavior, TTL, payload bytes, configured and
  achieved PPS, packet count, and selected network scenario.
- **UI-04:** Receiver drill-down MUST show identity/topology, subscriptions,
  counters, missing ranges, reordering, duplicates, timestamp capability, clock
  status, and recent events. Failure-only filtering and search MUST scale to
  1,000 receivers without rendering 1,000 continuously changing full panels.
- **UI-05:** Live timing summaries MUST state their receiver coverage and whether
  values are provisional or sampled. Unsampled final per-sequence reconciliation
  MUST remain mandatory for timing acceptance.
- **UI-06:** Live stream viewing means statistics and bounded packet-header
  inspection, not printing every payload. Inspection MUST be bounded and must
  not compromise evidence capture. Display refresh SHOULD default to 4 Hz.
- **UI-07:** Color MUST be supplemented by text states. Keyboard navigation,
  help, terminal resize, and a useful compact layout MUST be supported. Final
  reports MUST remain accessible after reconnecting.
- **UI-08:** A prominent reception-health panel MUST turn green after valid
  traffic without gaps and latch red upon a sequence-gap observation. A later
  reordered packet may resolve the final loss count, but MUST NOT clear this
  historical warning. Instrument errors and confirmed final loss MUST also be
  conspicuous. A deliberate sender pause MUST NOT create a loss alarm.
- **UI-09:** Health history MUST survive pause, resume, stop, completion, and
  TUI reattachment. Only a new/reset run clears its history. Green MUST describe
  sequence reception history, not substitute for an acceptance verdict.
- **UI-10:** Play (▶), pause (Ⅱ), stop (■), and reset (↺) controls MUST have text
  labels and keyboard shortcuts. Transport state MUST be separate from the
  retained green/red reception-health state.
- **UI-11:** Sender and receiver roles MUST be distinguishable by a persistent
  heading and text, with color as an additional cue. Live MUST show only
  role-relevant metrics and controls, with setup and diagnostic details in
  separate views. Primary health, progress, and controls MUST fit at 80×24.

## 8. Verdicts and retained evidence

- **RES-01:** Report delivery, timing, offered-load conformity, and completeness
  separately. Overall PASS requires all to pass. A demonstrated requirement
  violation yields FAIL even if other evidence is incomplete; otherwise unresolved
  evidence yields INCONCLUSIVE. Operator abort yields ABORTED with any known
  violations preserved. Continuous diagnostics do not receive a finite-run PASS.
- **RES-02:** The baseline MUST require all 1,000 expected receivers to deliver
  all 1,000,000 unique packets, with zero missing packets and qualified timing
  for every sequence. Missing receivers MUST never disappear from denominators.
- **RES-03:** Evidence MUST include the manifest and digest, software/protocol
  versions, identities and topology, environment capabilities, transmit summary,
  per-receiver sequence presence and timestamps, clock evidence, event log,
  artifact checksums, and machine-readable verdicts with reasons.
- **RES-04:** Offline reconciliation MUST reproduce verdicts from saved evidence.
  Human summaries MUST name affected streams, receivers, sequence ranges, worst
  arrival spread, and the receivers associated with its extrema.
- **RES-05:** Evidence capture MUST be capacity-planned. One million 64-bit
  timestamps uses about 8 MB per receiver per stream; 1,000 receivers require
  about 8 GB in aggregate before metadata, bitmaps, and encoding overhead.
  Upload SHOULD be staggered or chunked so collection does not flood the test
  network. Online summaries MUST NOT replace full evidence.

## 9. Performance and verification

- **PERF-01:** No universal PPS guarantee is assumed. Every published envelope
  MUST specify hardware, OS, NIC/driver, MTU, payload, stream count, receiver
  topology, timestamp backend, pacing tolerance, and measured instrument drops.
- **PERF-02:** Receiver packet processing MUST avoid per-packet heap allocation
  and synchronous UI or control-plane work. Any evidence-queue overflow or
  storage failure MUST be surfaced and prevent a pass.
- **PERF-03:** Sustaining 1,000 registered receiver agents and reconciling the
  baseline evidence are system acceptance targets requiring measured validation.
  Synthetic scale tests MUST be labeled and MUST NOT substitute for distributed
  network acceptance. Required PPS and finalization time remain owner decisions.

## 10. Required acceptance cases

1. Complete finite run: every expected sequence arrives and qualified spread is
   within threshold; all requirements conform, so overall PASS.
2. Exactly one missing packet at exactly one receiver: delivery FAIL identifying
   that receiver and sequence. Repeat for first, last, and all packets missing.
3. Reordering with eventual complete delivery: no final loss; report reordering.
4. Duplicates and foreign-run traffic: no inflation of unique delivery.
5. One sequence has spread definitely above 10 ms: timing FAIL, even if aggregate
   timing percentiles appear healthy. Exactly 10 ms with zero uncertainty passes.
6. Uncertainty straddles 10 ms, or clock evidence disappears: no timing PASS.
7. Missing agent/report, sender crash, malformed evidence, or disk exhaustion:
   cannot PASS; preserve partial evidence and explicit reasons.
8. Out-of-tolerance transmit pacing: cannot PASS the requested offered load.
9. TUI detach/reattach: packet processing and evidence remain continuous.
10. ASM/v2 and SSM/v3 lab scenarios: verify memberships on the wire; reject
    incompatible profiles and disclose unverified router-protocol assumptions.
11. Offline reconciliation reproduces the original verdict and detects tampered
    or incomplete artifacts.
12. Baseline distributed test: 1,000,000 packets to 1,000 declared independent
    endpoints at an agreed PPS/payload, with topology and instrument qualification
    retained. This is a release gate for claiming the original customer target.

## Implemented management traffic controls (0.3)

- Configure per-endpoint minimum polling interval and an aggregate JSON-byte
  budget for routine telemetry, without reducing endpoint sequence tracking.
- Keep readiness, Pause, Stop and shutdown checks independent of telemetry debt.
- Pace post-run evidence transfers across the entire registry, retaining complete
  checksummed results and publishing the controller heartbeat during waits.
- Freeze multicast DSCP and management policy in each run manifest. Expose stream
  DSCP in Setup and management policy on a separate page; retain a minimal Live.
- Distinguish requested markings, observed packet markings and provisioned network
  queues. Do not claim a hard wire-rate cap from JSON-byte accounting.
- Report endpoint poll age. A small budget may make the UI update slowly; it must
  not change loss accounting or imply clock-qualified acceptance.
- Document that SSH client marking is one direction and the current connection
  also carries evidence. Independent bulk marking, physical deployment and
  congestion/scale qualification remain future work.

## Implemented console and registry controls (0.4)

- A console groups named, independently coordinated streams with one sender and
  a declared receiver registry each. Each stream has independent run IDs and
  complete per-endpoint results; no cross-stream simultaneous-start guarantee.
- The endpoint view identifies controller/sender/receiver roles, management
  targets, multicast interface/IP, states, packet counts and measured PPS.
- Operators add/edit/remove receivers and edit the sender between completed
  tests. Active tests freeze configuration; previous registries/reports remain.
- Adding a stream isolates agent roots and controller/evidence directories.
  Cross-stream edits reject shared agent roots and duplicate destination ports.
- GitHub CI checks Linux/macOS code quality, multicast/terminal lifecycle and
  Linux container integration including concurrent senders and registry changes.
- Traffic budgets are per stream. Software bridges and namespaces do not prove
  physical receiver diversity, 1,000-receiver scale or qualified timing.
