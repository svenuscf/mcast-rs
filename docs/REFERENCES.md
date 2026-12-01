# Technical references

Consulted for the requirements draft on 1 December 2026. Proposed design choices
in this repository are project decisions, not guarantees made by these sources.

- [Original multicast tester](https://github.com/svenuscf/mcast), especially
  [msend.java](https://github.com/svenuscf/mcast/blob/master/msend.java) and
  [mreceive.java](https://github.com/svenuscf/mcast/blob/master/mreceive.java).
  Establishes provenance and the original configurable sender/receiver workflow.
- [Cisco TRex stateless documentation](https://trex-tgn.cisco.com/trex/doc/trex_stateless.html)
  and [console documentation](https://trex-tgn.cisco.com/trex/doc/trex_console.html).
  Reference for stream configuration, live statistics, and the console/TUI model.
- [Ratatui](https://ratatui.rs/). Proposed Rust terminal UI library; the initial
  implementation will select and pin its dependencies separately.
- [Linux ip(7)](https://man7.org/linux/man-pages/man7/ip.7.html).
  Socket-level group/source membership, interface, TTL, and IPv4 behavior.
- [Linux IP sysctls](https://www.kernel.org/doc/html/latest/networking/ip-sysctl.html).
  `force_igmp_version` is an interface setting with compatibility behavior;
  a requested version is not proof of observed wire reports.
- [Linux socket timestamping](https://docs.kernel.org/networking/timestamping.html).
  Defines software/hardware timestamp generation and clock interfaces.
- [Linux socket(7)](https://man7.org/linux/man-pages/man7/socket.7.html).
  Receive-buffer controls and `SO_RXQ_OVFL` drop accounting.
- [LinuxPTP ptp4l](https://www.linuxptp.org/documentation/ptp4l/) and
  [phc2sys](https://www.linuxptp.org/documentation/phc2sys/).
  Clock synchronization components; deployment must still establish error bounds.
- [RFC 4607: Source-Specific Multicast](https://www.rfc-editor.org/rfc/rfc4607).
  Defines source-specific subscriptions and the IPv4 SSM address range.

The requirements also incorporate the owner's clarified historical acceptance
target from this project discussion: one million total packets, one thousand
receivers, zero missing packets, and same-packet arrival spread at most 10 ms.

- [OpenSSH ssh_config](https://man.openbsd.org/ssh_config): strict host-key
  verification and noninteractive management transport.
- [flock(2)](https://man7.org/linux/man-pages/man2/flock.2.html): kernel-owned
  advisory locks for exclusive controller/agent ownership.
