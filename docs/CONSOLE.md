# Multi-stream console (0.4)

The console groups independently coordinated streams. Each stream has one
sender, its own receiver registry, group/port, run UUIDs, sequence tracking and
full evidence. Different sender machines can run concurrently. Multiple streams
can also share a sender machine if resources permit; that is not evidence of
multiple independent physical paths.

## Current clab-ubuntu lab

Open from your Mac:

```sh
ssh -t svenus@192.168.12.244 'cd /home/svenus/mcast-rs-console && lab-state/controller-lab/bin/mcast-rs --console lab-state/controller-lab/console.json'
```

The v0.4 lab has its own `mcast-rs-v04` bridge and containers. Earlier labs and
saved results are preserved. Two streams use `mcast-rs-v04-tx` and
`mcast-rs-v04-tx2`, with receiver containers `mcast-rs-v04-rx1` and
`mcast-rs-v04-rx2`. Both receivers participate in both streams. A spare
`mcast-rs-v04-rx3` is available for adding a receiver. Exact addresses and
transport entries are saved in `lab-state/controller-lab/endpoints.json`.

## Console controls

- **Up/Down:** select a named stream.
- **s / p / x / r:** Start, Pause/resume, Stop or Reset the selected stream.
- **S / X:** request Start or Stop at all streams. Each stream has its own
  readiness barrier; there is no cross-stream simultaneous-start guarantee.
- **Enter:** open the selected stream's familiar Live/Setup/Details/Management
  views. Press **q** there to return to the console.
- **n:** add a stream and sender. The form copies the selected stream's receivers
  and settings, proposes the next port and creates independent agent/result
  directories. Edit the sender's name, transport, container/SSH host, multicast
  interface/IP, stream name, group and port as needed. Enter edits a field;
  arrows select; **w** creates the stream. No traffic starts automatically.
- **q / Ctrl-C:** detach the console. Measurement workers continue running.

The console is an operator view, not another measurement engine. Independent
controller workers own readiness, lifecycle and evidence. A failed stream does
not silently remove receivers or change another stream's expected count.
Bulk commands are independent requests, not an atomic all-stream transaction.
Telemetry/evidence budgets apply per stream; concurrent streams add to the
shared management link load. Set each budget accordingly.

## Add or change a receiver

Open the relevant stream with Enter, then press **5 Endpoints**.

- **a** copies a receiver entry into an Add form. Set a unique endpoint name,
  management transport/target, multicast interface/local IPv4 and agent directory.
  Copying an unchanged target/root is rejected as duplicate ownership.
- **e** edits the selected endpoint, including the sender.
- **d** removes the selected receiver. The last receiver and sole sender cannot
  be removed; edit the sender or add another stream instead.
- **Enter** edits a form field; arrows select; **w** saves; Esc cancels an edit,
  then Esc again closes the form.

Endpoints must already exist and have the same app version. Adding a registry
entry does not install software or provision a host/container. For a Docker
receiver use its real container name and multicast interface IPv4. For SSH,
`user@host` identifies management reachability; interface/IP identify multicast
traffic. Optional SSH container names support agents inside a remote Docker host.

Changes are accepted only when the stream is IDLE or COMPLETE with no unfinished
measurement. The old registry/report link is archived under `registries/`, and
complete reports remain under `rounds/RUN_ID/`. Live becomes IDLE for the new
registry, avoiding labels that mix old counts with new receivers. Start then
creates a fresh run and requires every configured receiver to be ready.

To add the spare lab receiver, enter `rx3`, transport `docker`, container
`mcast-rs-v04-rx3`, interface `eth0`, its IPv4 from `endpoints.json`, and root
`/work/agent-runs`. The SSH fields are unused for this Docker entry.

## Identify what is running

The console has a yellow CONTROLLER heading and lists named streams/senders.
Within a stream, Endpoints shows a CONTROL row for the local controller worker,
a cyan SENDER row and magenta RECEIVER rows. Management target and the selected
endpoint's multicast IP/interface identify where each role runs.

- **READY:** agent responds to management; a multicast socket has not necessarily
  been opened. Idle agents are probed every five seconds and disconnected agents
  retried. This does not prove packet reception.
- **ARMED:** sender prepared and waiting for controller authorization.
- **LISTENING:** receiver socket bound and membership requested. Increasing
  receiver PACKETS confirms actual reception.
- **RUNNING:** sender active. Its increasing PACKETS counter confirms sends.
- **PAUSED:** sender paused; receivers keep listening and sequence state remains.
- **FINALIZED / ABORTED:** stopped with complete or partial evidence retained.
- **ERROR / OFFLINE / STALE:** inspect Details; do not interpret old counts as
  proof of current traffic. The CONTROL row uses the worker heartbeat.

PPS is measured from successive endpoint snapshots and their timestamps, not
inferred from the configured rate. A dash means no rate interval is available.
Details shows poll age; slow telemetry can make displayed rates historical.
Per-stream Live retains the original sticky green/red health and cassette
controls. A historical gap remains red even if reordered packets later fill it.

## Import another environment

Edit `examples/controller.ssh.json` for real endpoint addresses, interfaces,
trusted SSH identities, executable locations and writable absolute directories.
The supplied addresses and `.example` hosts are documentation placeholders.
Then:

```sh
mcast-rs --console-create controller.json console.json
mcast-rs --console console.json
```

The console file references absolute per-stream config paths and a dedicated
console state directory. Keep them in place. Existing base-controller runs are
retained when imported. A controller root belongs to one console; all streams
must use different agent control roots. Subsequent Setup/Endpoint edits enforce
cross-stream ownership and port constraints.

Each stream requires a distinct UDP destination port in this socket prototype,
including when groups differ. Receivers use exclusive wildcard UDP binds;
sharing a port would need a separately qualified demultiplexing design.
No clock-qualified same-packet timing or 1,000-receiver scale claim is made.
A delivery-complete run stays INCONCLUSIVE overall while timing is UNQUALIFIED.

For scripts, `--console-init FILE` starts/registers the stream workers without
traffic. `--console-command FILE STREAM|all start|pause|stop|reset|shutdown`
queues commands and prints their IDs. Receipts remain in each controller's
`processed/`; a queued request is not proof of successful execution.
