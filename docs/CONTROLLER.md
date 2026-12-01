# Coordinated multicast controller

Version 0.2 adds one control window for a sender and a fixed set of receivers.
The standalone modes remain available. No manual session-file exchange is
needed in managed mode.

## Operator workflow

- **s Start:** generates a fresh run ID, prepares every registered endpoint,
  waits for all receiver sockets to bind/join and the sender to arm, then
  authorizes traffic. Starting after completion creates a new shared session.
- **p / Space:** pauses/resumes the sender. Receiver sequence state and green/red
  history remain intact; receivers continue listening.
- **x Stop:** stops all endpoints, collects partial evidence, and saves an
  aborted result. It does not turn an interrupted run into a delivery pass.
- **r Reset:** closes and saves the old run, prepares a fresh run ID at every
  endpoint, and restarts at sequence 1 after the readiness barrier. If an
  endpoint cannot confirm shutdown, reset is blocked rather than reusing ports
  or discarding its evidence.
- **q / Ctrl-C:** detaches the UI. The controller worker and measurement continue.
- **2 Setup:** edit stream parameters; **w** saves them for the next run. Settings
  cannot change an armed or running manifest. **3 Details** shows registration,
  per-endpoint progress/errors, and artifact paths.

The controller observes sender completion over the reliable control channel and
finalizes every receiver after its drain interval. A receiver missing the last
packet—or the entire stream—does not need a later multicast packet or an
unreliable multicast end marker to expose its loss.

Receiver readiness currently proves socket creation and membership request
success. It is not a warm-up traffic or IGMP/PIM forwarding qualification.
Arrival timestamp collection and clock qualification remain unimplemented;
timing and overall acceptance cannot PASS. A complete delivery result is a
diagnostic result, not the original 1,000-receiver / 10 ms qualification.

## clab-ubuntu lab

The controller has a separate internal bridge and three new containers. The
existing `mcast-rs-tx` / `mcast-rs-rx` standalone lab is unchanged.

Open the controller from your Mac:

```sh
ssh -t svenus@192.168.12.244 'cd /home/svenus/mcast-rs-prototype && lab-state/controller-lab/bin/mcast-rs --controller lab-state/controller-lab/controller.json'
```

Open optional read-only endpoint monitors after the controller registers its
agents:

```sh
ssh -t svenus@192.168.12.244 'docker exec -it mcast-rs-ctl-tx mcast-rs --watch-agent /work/agent-runs'
ssh -t svenus@192.168.12.244 'docker exec -it mcast-rs-ctl-rx1 mcast-rs --watch-agent /work/agent-runs'
ssh -t svenus@192.168.12.244 'docker exec -it mcast-rs-ctl-rx2 mcast-rs --watch-agent /work/agent-runs'
```

Use the controller's **s/p/x/r** controls; monitors follow the current session
automatically and do not expose competing controls. Reset clears health only
for the new session; every prior run remains saved.

The default profile is 10,000 packets at 200 PPS, a 256-byte UDP payload, group
239.20.20.1, port 5100 and TTL 1. Sender and receivers use separate Linux network
namespaces. This is a software-bridge lab, not a physical or routed-PIM test.

## Configuration and authenticated transport

A controller config registers one sender and one or more receivers by unique ID,
local interface/address, transport, and dedicated agent state directory. The
registry is fixed for the controller's lifetime; each round stores its own
immutable config, session, and digest. The lab generator writes an example to
`lab-state/controller-lab/controller.json`.

Transport choices:

- `docker`: executes `mcast-rs --agent ROLE ROOT` through the host's local Docker
  daemon. Run this controller on the Docker host, as in the command above.
- `ssh`: uses the system OpenSSH client with BatchMode and strict host-key
  verification. The target must already be trusted and support noninteractive
  authentication. Optional `container` launches the agent through remote Docker;
  without it, `executable` runs directly on that machine.
- `local`: launches an agent process on the controller host. This does not
  emulate independent receiver hosts or network namespaces.

An SSH transport entry has this shape (substitute a real interface/address in
the surrounding endpoint definition):

```json
{
  "kind": "ssh",
  "host": "svenus@192.168.12.244",
  "container": "mcast-rs-ctl-rx1",
  "executable": "mcast-rs",
  "root": "/work/remote-agent"
}
```

There is no plaintext management listener. Agents use bounded JSON-line frames
on process stdin/stdout; SSH supplies authentication, confidentiality and host
verification across machines. Local Docker/process access relies on OS/daemon
permissions. Run/controller IDs and advisory locks prevent accidental competing
controllers; they are not a security boundary against the same authorized OS
user. SSH credentials are not copied into profiles or artifacts.

## Evidence and recovery

The controller's state directory contains `snapshot.json`, agent logs, processed
command receipts, and `rounds/RUN_ID/`. Each round retains:

- its frozen manifest and expected receiver registry;
- a readiness/start/control event journal;
- complete per-endpoint results fetched in bounded chunks, with SHA-256 checks;
- a summary distinguishing complete delivery, loss, abort, and missing evidence.

Live telemetry truncates long missing-range lists; final reconciliation fetches
the complete artifacts and validates their identities, counts, and ranges.
Missing receivers/results never disappear from the expected denominator.
Coordinated runs retain the endpoint's local evidence too.

One advisory lock owns each agent/control directory. A new preparation cannot
replace an active measurement. Reopening the same controller resumes its worker
or saved view; after an interrupted controller process, recovery attempts to stop
and preserve the old run rather than automatically replaying traffic. An
unconfirmed endpoint prevents a fresh reset. Active-controller heartbeat loss
is shown as unavailable, not as a green live result.

To stop a detached controller, use the explicit shutdown command on its host:

```sh
lab-state/controller-lab/bin/mcast-rs --controller-command lab-state/controller-lab/controller shutdown
```

## Build and checks

On the Linux Docker host:

```sh
docker build -t mcast-rs:controller .
python3 scripts/controller_lab.py setup
python3 scripts/controller_lab.py test
python3 scripts/check_controller_ui.py
python3 scripts/controller_lab.py recovery
```

Checks cover two-receiver readiness, continuous sequence state through pause,
coordinated reset/stop, full artifact collection, a missing required receiver
blocking all transmission, tail loss finalized without an end marker, and the
actual controller TUI controls. The initial qualification is this small lab;
1,000-receiver control-plane performance and physical-network timing are future
release gates.

The TUI checks also exercise detach/reattach and a read-only receiver monitor
following resets. Recovery checks deliberately terminate an owned test
controller and verify that reopening it aborts and preserves the interrupted
run without silently replaying traffic. SSH management has also been exercised
from the Mac controller to all three Linux Docker agents, with both receivers
delivering the complete 100-packet stream.
