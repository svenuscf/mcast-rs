# Project intent

## Origin

Chun Fung Wong developed the original multicast tester roughly twenty years
before this project. Its Java sender and receiver provided configurable traffic,
sequence-based loss indication, live counters, and conspicuous status changes.
The available source identifies a version 2.0 revision dated 5 September 2016.

The motivating financial customer needed one million multicast packets delivered
to one thousand receivers, without a single missing packet at any receiver, and
with no more than 10 ms between the earliest and latest arrival of the same
packet across those receivers.

This is a delivery and fairness-of-arrival requirement. A good average cannot
compensate for one receiver missing one packet or receiving it too late.

## Purpose

Build a trustworthy, accessible multicast test instrument in Rust. An operator
should be able to configure a test through a TUI, observe streams live, locate
failures, and retain enough evidence for another engineer to reproduce the
verdict without trusting a screenshot.

The simple workflow of the original tool remains important. A quick local test
must not require deploying a thousand-node system. A distributed acceptance run
must not pretend that a local test proves distributed behavior.

## Principles

1. Measure every expected sequence at every expected receiver in acceptance mode.
2. Preserve raw multicast behavior: no data retransmission, repair, or hidden
   recovery. A reliable channel may transport control messages and evidence.
3. Distinguish missing delivery from missing evidence and receiver overload.
   Receiver overload still means delivery failed at the selected boundary;
   diagnostic counters do not excuse it or prove a network root cause.
4. Treat timestamp source, clock alignment, and uncertainty as evidence.
5. Keep display refresh, logging, and remote control off the packet-processing
   critical path.
6. Make configuration and results reproducible, versioned, and inspectable.
7. Prefer a small measured implementation over an unproven throughput promise.

## Meaning of a receiver

A receiver is a named measurement endpoint with a declared host, network
namespace if applicable, interface, timestamp boundary, and subscriptions.
One thousand processes sharing a NIC do not establish delivery across one
thousand independent network paths. Reports must state physical and emulated
topology explicitly.

## Non-goals for the first implementation

- Replacing TRex as a general-purpose traffic generator.
- Implementing a router, PIM daemon, or raw IGMP host-emulation engine.
- Requiring DPDK, AF_XDP, or NIC bypass before socket performance is measured.
- Proving application processing latency from a NIC receive timestamp.
- Supporting arbitrary production financial feed formats.
- Providing IPv6/MLD, a browser GUI, or automated router configuration initially.
- Claiming a universal PPS ceiling independent of payload size and hardware.

## Success

The project succeeds when an engineer can demonstrate the baseline requirement
on a declared topology, deliberately introduce a single missing packet or timing
violation, and receive a correct, explainable result in each case. If the
instrument cannot establish the answer, it must say so explicitly.
