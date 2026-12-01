# Prototype protocol and evidence

Version 1, diagnostic scope. This is independent of the historical Java wire
format; Java/Rust interoperability is not currently supported.

Controller mode in 0.3 retains this data format. Agent management protocol 2
adds an explicitly frozen multicast DSCP field to shared profiles/sessions; it
rejects older agents before sender release. Its management protocol is
separate JSON-line RPC over authenticated SSH or a local process/Docker channel.
Managed senders create their socket and enter ARMED without sending. GO is only
issued after every required receiver reports joined membership for the frozen
manifest digest. Managed receivers retain state through pause and await reliable
controller finalization, including when final packets never arrive. A managed
reset closes the previous run and prepares a new UUID at every endpoint.

## UDP payload

The payload begins with a fixed 40-byte header. All multi-byte integers use
network byte order (big endian):

- Bytes 0–3: ASCII `MCST` magic.
- Byte 4: protocol version, currently 1.
- Byte 5: reserved flags, currently 0; other values are rejected.
- Bytes 6–7: header length, currently 40; other lengths are rejected.
- Bytes 8–23: 128-bit run UUID in its byte representation.
- Bytes 24–31: unsigned 64-bit stream ID, currently 1.
- Bytes 32–39: unsigned 64-bit sequence number, range 1 through N inclusive.
- Remaining bytes: zero-filled padding up to the configured UDP payload length.

Standalone Sender and Receiver roles share a version 1 session definition with
the same UUID and expected range, independent of their local interface choices.
The sender has no receiving socket and disables host multicast loopback. The
receiver has no sending socket, filters the session's expected source, and joins
the group on its own local interface. A sender's delivery verdict is NOT_OBSERVED.

The sender allocates one payload buffer and updates its header per packet. The
receiver allocates one reusable receive buffer and sequence bitmap. A packet
must match the run UUID, stream ID, source IPv4 address, and configured payload
length before contributing to delivery counters. Payload padding integrity is
not checked; this is delivery accounting, not an application-data integrity test.

## Local manifest and results

The version 1 manifest contains the UUID and frozen profile, including N. This
separate expected range permits first-packet, last-packet, and total loss to be
detected. The receiver joins the selected ASM membership before sending begins.
Membership success is not reported as a warm-up or network readiness proof.

The worker owns acquisition. The UI reads JSON snapshots about four times per
second; the worker publishes about ten times per second outside the packet
threads. Snapshot files are replaced atomically. This is not a power-loss durable
evidence format or a replacement for the planned chunked timestamp artifacts.

Final missing ranges are inclusive and represent the complement of the received
sequence set. Duplicates are excluded from unique delivery. A first arrival below
the highest already observed sequence is counted as reordered; later duplicates
are counted only as duplicates. Live gaps exclude the not-yet-observed tail and
are provisional; final missing ranges cover the whole expected sequence space.

After sender completion, reception continues for the configured drain interval.
An explicit STOP marker aborts the run. PAUSE suspends sending while the receiver
continues listening; removing it resumes at the next sequence without resetting
the bitmap or sending a catch-up burst. Acknowledged pauses are counted. RESET
finalizes the previous partial run with a RESET reason, then the worker creates
a new run UUID, manifest, and result directory and restarts at sequence 1. The
previous directory links to its successor through `next_run.json`; old artifacts
are retained. In-flight packets with the old UUID are foreign to the new run.
These controls work independently of TUI attachment.

The receiver records the first observed sequence-gap position persistently in
snapshots and results. This historical marker is not cleared when reordered
packets fill the bitmap. The TUI uses it for the latched red warning while final
loss accounting continues to use the complete received set. Green/red history
survives stopping; a reset/new run creates a fresh history. No deliberate pause
is interpreted as packet loss. This version does not implement a separate
traffic-silence timeout alarm.

Standalone receivers automatically finalize once all expected sequences arrive.
Otherwise they keep listening until an operator confirms sender completion with
FINISH (TUI **f**), then drain and calculate missing ranges including an absent
tail or whole stream. STOP still means abort. Network reset requires a fresh
shared session exchange; the automatic reset/restart protocol above is Local
mode only. No end-of-stream claim is inferred from silence or an unreliable
multicast marker.

No packet repair or retransmission occurs.
Acquisition errors are visible, and snapshots without a fresh heartbeat are stale.
Post-finalization packets are not captured by this prototype.

## Timing and load

Sender scheduling uses monotonic time. After a send, the next deadline is one
interval after send completion. This prevents catch-up bursts and intentionally
allows achieved PPS to fall below target under load. The UI shows interval PPS;
the result stores elapsed acquisition time, sent count, and maximum deadline
lateness. Elapsed time includes drain, so sent/elapsed is not steady-state PPS.
There is no implemented offered-load tolerance verdict yet.

There are no receive timestamps or qualified clock evidence in this version.
Delivery can be COMPLETE, FAIL, ABORTED, or INCONCLUSIVE; overall acceptance
cannot PASS. Complete same-host loopback reception is a diagnostic observation,
not a substitute for the distributed arrival-spread requirement.
