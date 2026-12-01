# Coordinated multicast controller

Version 0.4 provides a control window for one sender and a receiver registry.
For multiple senders, use the [multi-stream console](CONSOLE.md).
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
existing `mcast-rs-tx` / `mcast-rs-rx` standalone lab and earlier 0.2 controller
lab and the 0.3 management lab are unchanged. Version 0.4 is staged separately under
`/home/svenus/mcast-rs-console` with the `mcast-rs-v04-*` containers.

Open the controller from your Mac:

```sh
ssh -t svenus@192.168.12.244 'cd /home/svenus/mcast-rs-console && lab-state/controller-lab/bin/mcast-rs --controller lab-state/controller-lab/controller.json'
```

Open optional read-only endpoint monitors after the controller registers its
agents:

```sh
ssh -t svenus@192.168.12.244 'docker exec -it mcast-rs-v04-tx mcast-rs --watch-agent /work/agent-runs'
ssh -t svenus@192.168.12.244 'docker exec -it mcast-rs-v04-rx1 mcast-rs --watch-agent /work/agent-runs'
ssh -t svenus@192.168.12.244 'docker exec -it mcast-rs-v04-rx2 mcast-rs --watch-agent /work/agent-runs'
```

Use the controller's **s/p/x/r** controls; monitors follow the current session
automatically and do not expose competing controls. Reset clears health only
for the new session; every prior run remains saved.

For scripts targeting this staged lab, set `MCAST_LAB_PREFIX=mcast-rs-v04` and
`MCAST_LAB_IMAGE=mcast-rs:console`. Other lab setups can use their own prefix;
the historical default names are retained when these variables are absent.

The default profile is 10,000 packets at 200 PPS, a 256-byte UDP payload, group
239.20.20.1, port 5100 and TTL 1. Sender and receivers use separate Linux network
namespaces. This is a software-bridge lab, not a physical or routed-PIM test.

## Configuration and authenticated transport

A controller config registers one sender and one or more receivers by unique ID,
local interface/address, transport, and dedicated agent state directory.
**5 Endpoints** adds/edits/removes receivers or changes the sender between tests.
Each running test freezes its registry, config, session and digest; replacing
the idle registry preserves prior reports and archives the old registration. The lab generator writes an example to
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
  "container": "mcast-rs-v04-rx1",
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

## Management traffic and QoS (0.3)

**4 Management** edits polling and transfer budgets without adding counters to
Live. Select a field, press Enter, edit, and press **w** to apply. These settings
are frozen during a run, just like stream parameters. **2 Setup** adds multicast
DSCP. Old JSON configs default to multicast DSCP 0 and these management settings:

```json
"management": {
  "poll_ms": 1000,
  "telemetry_bytes_per_sec": 65536,
  "evidence_bytes_per_sec": 262144,
  "ssh_dscp": null
}
```

`poll_ms` is the minimum interval per endpoint during RUNNING/PAUSED. One shared
pacer limits aggregate routine status traffic across the registry, visiting
endpoints in turn. A small budget stretches the actual refresh interval;
**3 Details** shows the last poll age of each endpoint. It also shows cumulative
routine telemetry and evidence JSON bytes. Endpoint measurement continues
independently at full fidelity; slower telemetry does not sample the packet
sequence tracker.

Budgets count serialized JSON requests **and** responses, including newline and
JSON escaping. They do not include SSH encryption, authentication, TCP/IP,
Ethernet, acknowledgments, or retransmissions. This is application pacing, not a
hard link bandwidth cap. Each pacer permits an initial RPC, then delays the next
RPC by the actual byte cost divided by its rate. There is no saved burst credit.
A status RPC can be up to the protocol frame limit; evidence uses chunks of at
most 32 KiB of artifact data, with additional JSON overhead. A final RPC need
not finish repaying its pacing debt before the report is saved.

Readiness, registration, urgent commands, and shutdown/finalization status checks
bypass the routine telemetry pacer. Thus Stop/Pause do not wait for polling debt;
they remain subject to existing synchronous RPC timeouts and OS scheduling.
Low telemetry rates can delay observing sender completion and exposing loss in
the controller, while the endpoint still records it immediately. Stop/Reset are
processed by the worker between polling rounds. Evidence collection starts
after measurement termination; it shares one aggregate transfer pacer across
all endpoints and keeps publishing the controller heartbeat while waiting.
Controls submitted during collection are processed once collection finishes.

`stream.dscp` is a decimal 6-bit DSCP (0–63). The sender writes it to the IPv4 DS
field with ECN bits zero. It is part of the shared session and frozen manifest;
receiver and sender profiles must agree. Choose the class that matches the
application being tested. `management.ssh_dscp` accepts 0–63 or null (`default`
in the UI). Null preserves the system SSH policy. An explicit value supplies
OpenSSH's full DS-field value for both interactive/noninteractive IPQoS slots,
and disables connection sharing so an existing master cannot silently override
that choice. Client marking affects **controller-to-agent SSH packets only**;
reply marking needs SSH server or network configuration. Docker/local transports
use process pipes and have no management IP packets to mark.

Control, telemetry and evidence still share one authenticated SSH connection
per endpoint. Evidence therefore has that connection's marking too; there is
no independent bulk DSCP in this release. It is throttled after measurement
ends. Separating bulk traffic into another transport/class remains future work.
Management IPs can already differ from multicast interface IPs. Dedicated
management interfaces/paths avoid shared link contention; VLAN/VRF separation
on one physical link does not by itself provide that isolation.

Use a bounded assured management allocation, with a configured ceiling. CS2
(decimal 16) is an example for OAM, not an automatic default or a request for
unlimited strict priority. Match your actual network policy. See
[RFC 4594](https://www.rfc-editor.org/rfc/rfc4594.html) and OpenSSH's
[IPQoS parser](https://github.com/openssh/openssh-portable/blob/master/misc.c).
Marking alone does not provision a queue or prove forwarding policy.

Agent protocol 2 prevents a new controller silently mixing with older agents
that cannot preserve the DSCP session field. Update controller and agents
together. Physical-host installation remains a separate deployment task.

### Isolated management-path check

```sh
docker build -t mcast-rs:management .
docker build -f Dockerfile.qos-lab -t mcast-rs:qos-lab .
python3 scripts/check_management_lab.py
```

The test creates four containers on two internal bridges, with ephemeral SSH
keys and no published ports. It compares separate-interface OOB SSH, shared-data
interface SSH, and shared-interface CS2 SSH with a bounded HTB management queue.
Each baseline transfers 600 packets to two receivers; PCAP verifies multicast
DSCP and management-path placement, and queue counters verify classification.
A further lossy run checks multi-chunk evidence, checksums, exact missing ranges,
and aggregate transfer pacing. Artifacts stay under ignored `lab-state/`; test
containers/networks are removed. This is functional coverage of software paths,
not proof of performance under congestion, physical isolation, 1,000 receivers,
or same-packet arrival spread. Timing remains UNQUALIFIED.
