# Prototype protocol and evidence

Version 1, diagnostic scope. This is independent of the historical Java wire
format; Java/Rust interoperability is not currently supported.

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
An explicit STOP marker aborts the run. No packet repair or retransmission occurs.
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
