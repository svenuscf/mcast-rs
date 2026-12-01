# Version 0.3 validation

Validated on macOS (Apple Silicon) and the isolated clab-ubuntu Linux Docker lab
on 1 December 2026. These are diagnostic checks, not acceptance qualification.

- All 22 Rust tests passed locally and in the Linux build; formatting and
  Clippy with warnings denied passed locally.
- A real 80×24 terminal opened Management, edited/applied the polling interval,
  and displayed the multicast DSCP field in Setup.
- Separate-interface out-of-band SSH, in-band SSH, and in-band SSH with a bounded
  CS2 queue each delivered all 600 packets to both receivers. The low telemetry
  budget was 2,048 JSON bytes/s; measured routine traffic respected aggregate
  pacing with allowance for one RPC at the measurement-window boundary.
- Packet captures verified multicast DSCP 34, no SSH on the OOB case's data
  interface, and in-band SSH markings. HTB counters showed the reserved queue
  unused in baseline cases and used in the QoS case. This light-load test does
  not establish a performance benefit under congestion.
- Pause was observed at the sender in 0.44–0.473 seconds across the final runs,
  independent of telemetry pacing debt.
- A 12,000-packet run injected 50% data loss after management authentication.
  Receiver 1 captured 6,032 unique packets; its complete missing set exactly
  matched the saved result. Full evidence exceeded one chunk; checksums,
  cross-endpoint transfer pacing and the dashboard's 64-range limit passed.
  The observed loss correctly produced FAIL. Timing remained UNQUALIFIED.
- Lifecycle regressions passed: readiness before GO, pause/resume without a
  sequence restart, reset preserving the old run, coordinated stop, a missing
  receiver preventing all transmission, and reliable finalization exposing
  tail loss without a multicast end marker.

Remote evidence is under
`/home/svenus/mcast-rs-management/lab-state/management-2e9f11c3c0`.
Its `comparison.json`, per-mode PCAPs, queue counters, event logs, manifests,
checksums and complete endpoint reports are retained. Lifecycle artifacts are
under the same project's `lab-state/controller-lab/tests`.

The ready v0.3 lab uses `mcast-rs-v03-{tx,rx1,rx2}` and its own internal bridge.
The earlier labs and saved runs were preserved. No physical-host deployment,
1,000-receiver scale test, clock qualification or 10 ms arrival-spread test was
performed. No application QoS class is assumed by default.
