# Version 0.4 validation

Validated on 1 December 2026 with 27 passing Rust tests, formatting and Clippy
with warnings denied. Host-local multicast and real terminal lifecycle checks
passed on macOS. A fresh Linux Docker lab passed the following real keyboard
and network checks:

- Display CONTROL/SENDER/RECEIVER roles at 80×24 and add a third receiver through
  the endpoint form. All three received all 1,800 packets.
- Attempt to remove a receiver during a run; reject the change while preserving
  the original run UUID and three-receiver expectation.
- Continue agent heartbeat probes after a completed run without changing its
  run ID or saved evidence.
- Add a second named stream/sender through the console with independent state
  and agent roots. Two sender namespaces ran concurrently with three receivers
  per stream; both streams delivered every expected packet.
- Pause one stream while the other continued sending; resume without sequence
  gaps. Clean delivery stayed INCONCLUSIVE overall because timing is unqualified.
- Reject a Setup edit that would reuse another stream's UDP destination port.
- Remove a receiver after completion; preserve the old three-receiver manifest,
  its complete receiver results and an archived registry/report reference.
- Open a selected stream and return to the console without stopping workers.
- Stage the complete two-sender example with a spare third receiver, without
  automatically generating traffic.

Previous controller regressions also passed: readiness before GO, pause/reset/
stop, preserving old evidence, missing-receiver prevention, automatic tail-loss
finalization, terminal detach/reattach, read-only receiver monitoring and crash
recovery without silent replay.

Fresh-check evidence is retained on clab-ubuntu under
`/home/svenus/mcast-rs-console/lab-state/verify-console/tests/`.
Earlier regression artifacts are under that project's
`lab-state/controller-lab/tests/`. Verification containers/networks were removed.
The separately staged v0.4 console is for interactive use.

GitHub CI repeats Linux/macOS code and local lifecycle checks plus the Docker
controller/console integration on clean hosted runners. See CI.md and the
repository Actions page for individual executions and diagnostic artifacts.

These checks use software bridges and network namespaces. They do not qualify
1,000 physical receivers, throughput ceilings, synchronized multi-stream release
or a 10 ms same-packet arrival spread. Kernel timestamp and clock qualification
remain unimplemented.
