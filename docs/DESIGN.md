# Proposed design direction

This describes the full intended architecture. A smaller local diagnostic slice
is implemented; README.md documents its limits. Normative full-system acceptance
behavior is in REQUIREMENTS.md, and actual dependencies are locked in Cargo.lock.

## Rust components

Use one repository with a Rust workspace. Separate protocol
encoding and reconciliation from OS-specific measurement and presentation:

- Core: profile validation, identities, sequence tracking, evidence schema, and
  deterministic verdict calculation.
- Linux engine: socket membership, transmit pacing, receive timestamps, and
  local evidence capture.
- Coordinator: manifests, readiness barrier, agent health, evidence collection,
  and offline reconciliation.
- TUI: configuration forms, live stream/receiver views, and report inspection.

Ratatui with Crossterm is the proposed terminal UI stack. A bounded control-plane
async runtime is reasonable; dedicated packet workers should own their sockets
and buffers. Benchmark before choosing batching, CPU affinity, or bypass paths.
Pin dependencies and select an MSRV only when an initial Cargo workspace exists.

Start with Linux UDP sockets and kernel receive timestamps. Treat hardware
timestamping as a capability-specific backend. Keep the core portable so macOS
or Windows diagnostic clients may be considered later, without promising that
they qualify the same timing boundary.

## Roles and process boundaries

The coordinator owns the run state; agents own local acquisition. The TUI is a
client of the coordinator. A local convenience workflow may start local services,
but their lifetime must not depend on terminal rendering.

A sender transmits each stream once; the network replicates multicast to its
receiver set. It must not turn the test into 1,000 unicast transmissions.

Control-plane authentication, profile exchange, telemetry, and evidence transfer
are separate from the measured multicast. An isolated management network is
preferred. If links are shared, report their use and bound telemetry traffic.

## Operator workflow

1. Create/load a profile in the TUI; choose a stream and edit its fields.
2. Assign named receivers and their interface/subscription settings.
3. Inspect preflight results: membership support, warm-up reception, clocks,
   timestamp boundary, MTU assumptions, expected duration, and storage budget.
4. Arm a frozen manifest after all required agents acknowledge readiness.
5. Start measured traffic and view live provisional statistics.
6. Drain, collect evidence, reconcile every sequence, and inspect final verdicts.
7. Export or reopen the report without rerunning traffic.

The baseline has one million total packets on one stream. Multiple streams are
supported explicitly, with per-stream counts and receiver sets; no ambiguous
global packet-count field is proposed.

## TUI information hierarchy

The overview emphasizes exceptions: readiness, traffic health, gap counts, clock
qualification, and finalization status. Stream rows lead to a stream editor or
live detail; receiver rows lead to evidence and events. A failure filter makes
one affected receiver discoverable among a thousand.

The prototype separates Live, Setup, Details, and Help, with persistent role
headings and role-specific metrics and controls. Live hides configuration and
diagnostic internals so the retained reception-health color is easy to inspect.
It is verified at 80×24. Broader planned views are Streams, Receivers, Events,
and Results. Stream
configuration uses forms and contextual help. Running profiles are read-only;
an operator can clone a profile for the next run. A bounded header inspector
provides packet identity samples without rendering every received packet.

Live gap counts are provisional. Live timing displays include coverage and may
use bounded diagnostic summaries. Final verdicts always reconcile all expected
sequences and receivers. Status text accompanies every color.

## Capture and reconciliation

A fixed sequence bitmap plus a timestamp array is a simple finite-run baseline.
Use the bitmap to distinguish missing data from a timestamp value of zero.
Record duplicate/reordering events in bounded diagnostics, while retaining the
first valid arrival for acceptance. Keep clock epochs and mappings alongside
timestamp data; a clock discontinuity must not silently corrupt comparisons.

Evidence should be written in chunks with sequence coverage, checksums, and
explicit completion metadata. Capture overflow is an instrument fault. Result
transfer is resumable; a receiver restart during acquisition cannot silently
create a continuous record.

At baseline scale, reconcile timestamp chunks across receiver artifacts without
requiring the full approximately 8 GB timestamp set in memory. Retain missing
ranges, per-sequence spread bounds, and extrema identities in reproducible
outputs. Define a binary evidence format before implementing capture; JSON is
appropriate for manifests and summaries, not necessarily each packet record.

## Multicast semantics

ASM and SSM describe receiver membership. IGMP policy belongs to the host
interface/namespace environment; observed reports establish actual behavior.
PIM describes the routed network under test. The UI should explain these layers
instead of presenting PIM as a sender socket option.

The first version supports ASM joins and single-source SSM subscriptions. General
IGMPv3 INCLUDE/EXCLUDE source-list editing and raw host emulation are later scope.
Protocol capture may require privileges and must be distinguished from ordinary
UDP operation; privilege absence must not become a false verification claim.

## Measurement limits

A kernel timestamp proves arrival at the stated kernel boundary, not delivery
through a financial application. A NIC timestamp changes that boundary and
requires supported packet filters and clock mapping. Synthetic receiver agents
sharing a NIC demonstrate software behavior, not independent network replication.

The same-packet cross-receiver spread needs aligned receiver clocks; it does not
need a send timestamp. Optional one-way latency is a separate metric and must
not complicate or substitute for the original acceptance criterion.
