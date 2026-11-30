# Separate sender and receiver

The prototype has three roles: Local (original same-host workflow), Sender, and
Receiver. Network roles use a shared version 1 session file with a UUID, group,
port, expected sender source address, payload size, packet count, rate, TTL, and
drain interval. Each endpoint independently selects its own local interface/IP.

This is manually coordinated IPv4 ASM diagnosis. There is no remote coordinator,
authenticated application control channel, clock qualification, or PIM/IGMP
protocol verification yet. Transfer session files through your normal trusted
management channel. A UUID/source filter provides isolation, not authentication.

## Two machines

1. Build with `cargo build --release --locked` on each supported target, or use
   the provided Docker image. An Apple Silicon executable cannot run on Linux
   x86_64; build for the actual target.
2. Start `mcast-rs --sender`. Open **2 Setup**, choose the transmitting interface with **i** and
   edit group, port, TTL, rate, size, and count. Press **e** to export a fresh
   `session.json` and select Sender mode. Do not start sending yet.
3. Copy `session.json` to the receiver's working directory. Start
   `mcast-rs --receiver`, open **2 Setup**, press **o** to import it, choose that host's receiving
   interface with **i**, then **s** to join and listen. Confirm LISTENING.
4. Press **s** on the sender. The sender reports send progress but explicitly
   cannot report receiver health. The receiver has the green/red sequence panel.
5. **p / Space** on the sender pauses/resumes without a sequence reset. The
   receiver continues listening and keeps its health history. A silent sender
   is not automatically a failed receiver.
6. The receiver automatically drains and finishes if every expected sequence
   arrives. If any packets are missing, it remains listening. After confirming
   that the sender has completed, press **f** on the receiver to drain and
   finalize the missing ranges. This also detects missing first, last, or all
   packets. Pressing **x** aborts instead and retains an incomplete result.

For a new network run, stop old endpoints, export a fresh session on the sender,
and import it on receivers. The one-key **r** reset remains available in Local
mode. Network mode deliberately requires redistributing the new session until
coordinated remote reset exists; changing only the sender's UUID would strand
receivers on the old session. Reopening a used profile restores its saved session;
Start reattaches without creating another worker or overwriting evidence. A new
test still requires a fresh shared session.

Receivers must listen before the sender starts to measure the whole stream.
Manual readiness/finalization is recorded as diagnostic operation; these runs
cannot claim the fully coordinated 1,000-receiver acceptance target. Same-packet
cross-receiver timing remains UNQUALIFIED.

## Docker lab on clab-ubuntu

The dedicated lab uses two containers on an internal Docker bridge, with distinct
network namespaces and eth0 addresses. Sender multicast loopback is disabled.
Frames cross the sender veth, Linux bridge, and receiver veth. The isolated bridge
does not publish ports or connect to existing containerlab networks.

Build and create on the Linux Docker host:

```sh
cd /home/svenus/mcast-rs-prototype
docker build -t mcast-rs:prototype .
python3 scripts/docker_lab.py setup
python3 scripts/docker_lab.py check
python3 scripts/check_network_ui.py
python3 scripts/docker_lab.py prepare
```

The setup adds a multicast route only inside each container. NET_ADMIN enables
that route and controlled `tc netem` tests inside these dedicated namespaces;
application workers run as the invoking user's UID/GID. The lab driver records
baseline delivery and a temporary egress-loss window, including receiver PCAPs,
JSON evidence, and qdisc counters under `lab-state/`. It removes its impairment
afterward and leaves both containers available for interactive work.

The prepare action creates fresh, matched profiles (10,000 packets at 200 PPS)
without starting traffic. For a quick test, open these in two Mac terminals:

```sh
ssh -t svenus@192.168.12.244 'docker exec -it mcast-rs-rx mcast-rs --profile /work/ready-receiver.json'
ssh -t svenus@192.168.12.244 'docker exec -it mcast-rs-tx mcast-rs --profile /work/ready-sender.json'
```

Press **s** on the receiver first, then **s** on the sender. Use `prepare` again
after both runs finish to create another fresh session. For custom settings,
use the general export/import workflow below.

Open a custom sender TUI from your Mac:

```sh
ssh -t svenus@192.168.12.244 'docker exec -it mcast-rs-tx mcast-rs --sender'
```

Open **2 Setup**, choose eth0, configure, and press **e**. In another SSH terminal, copy the exported
session between the host-mounted lab directories, then open the receiver:

```sh
cd /home/svenus/mcast-rs-prototype
cp lab-state/tx/session.json lab-state/rx/session.json
docker exec -it mcast-rs-rx mcast-rs --receiver
```

On the receiver open **2 Setup**, press **o**, select eth0, and **s**. Then press **s** in the
sender TUI. Both TUIs save their runs independently under their mounted `/work`.

Inspect or remove only this lab:

```sh
python3 scripts/docker_lab.py status
python3 scripts/docker_lab.py down
```

The driver checks ownership labels before removing its containers or network;
saved evidence remains. This lab validates Linux network transport through a
software bridge, not delivery across physical switches, routed PIM, or 1,000
independent hosts.

## Verified baseline (1 December 2026)

On clab-ubuntu, sender 172.26.0.2 and receiver 172.26.0.3 used separate Linux
network namespaces on the internal bridge. The clean run delivered all 1,000
packets. A controlled drop-window run sent 400 and received 275, identifying 125
missing packets and retaining the first-gap warning. Independent receiver PCAP
sequence sets matched the application's exact received/missing sets in both
cases. The impairment was removed after testing. Twelve Rust tests passed in
the Linux image; the Mac local pause/reset lifecycle also remained functional.

These are diagnostic results at 200 target PPS, not a throughput benchmark,
physical-network qualification, or 10 ms timing result. Full per-run records and
captures remain in `lab-state/`; future reruns may drop different packet counts.
