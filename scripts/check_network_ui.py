#!/usr/bin/env python3
"""Exercise Start and completed-session reopening through both real Linux TUIs.

Run on the Docker lab host after setup: python3 scripts/check_network_ui.py
Uses a separate test session/UDP port; leaves existing sessions untouched.
"""
import fcntl
import json
import os
import pty
import signal
import struct
import termios
import time
import uuid

import docker_lab as lab
from check_local_prototype import drain, close_ui


def open_ui(role, name):
    pid, fd = pty.fork()
    if pid == 0:
        os.environ["TERM"] = "xterm-256color"
        os.execvp("docker", ["docker", "exec", "-it", lab.NAMES[role], "mcast-rs",
                            "--profile", f"/work/{name}.json"])
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
    return pid, fd


def main():
    lab.check_owned()
    run_id = str(uuid.uuid4())
    name = f"ui-start-{run_id}"
    session = dict(schema_version=1, run_id=run_id, group="239.10.10.1", port=56000 + uuid.uuid4().int % 8000,
                   sender_source=lab.address("tx"), payload_bytes=256, packets=100, pps=200,
                   ttl=1, drain_ms=500)
    paths, terminals = {}, {}
    for role, kind in [("rx", "receiver"), ("tx", "sender")]:
        profile = {k: v for k, v in session.items() if k not in ("run_id", "sender_source")}
        profile.update(interface="eth0", source=lab.address(role), role=kind, session=session)
        (lab.DATA / role / f"{name}.json").write_text(json.dumps(profile))
        paths[role] = lab.DATA / role / "runs" / run_id

    def wait_for(predicate):
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            for _, fd in terminals.values():
                drain(fd, 0.02)
            value = predicate()
            if value:
                return value
            for path in paths.values():
                status = lab.read_json(path / "snapshot.json")
                assert not status or status["state"] != "ERROR", status
            time.sleep(0.02)
        raise AssertionError("Timed out waiting for Start in the network TUI")

    try:
        terminals["rx"] = open_ui("rx", name)
        drain(terminals["rx"][1])
        os.write(terminals["rx"][1], b"s")
        wait_for(lambda: (s := lab.read_json(paths["rx"] / "snapshot.json")) and s["state"] == "LISTENING")
        terminals["tx"] = open_ui("tx", name)
        drain(terminals["tx"][1])
        os.write(terminals["tx"][1], b"s")
        wait_for(lambda: all((path / "result.json").exists() for path in paths.values()))
        tx = lab.read_json(paths["tx"] / "result.json")
        rx = lab.read_json(paths["rx"] / "result.json")
        assert tx["sent"] == 100 and rx["counters"]["unique"] == 100, (tx, rx)
        assert rx["delivery"] == "COMPLETE" and not rx["missing_ranges"], rx
        print("PASS: Start in sender and receiver TUIs delivered 100/100 packets", flush=True)
        for role in list(terminals):
            close_ui(*terminals.pop(role))

        for role in ["rx", "tx"]:
            original = {p.name: p.read_bytes() for p in paths[role].iterdir()}
            terminals[role] = open_ui(role, name)
            output = drain(terminals[role][1])
            assert b"COMPLETE" in output and b"Session closed" in output, output[-2000:]
            os.write(terminals[role][1], b"s")
            output = drain(terminals[role][1])
            assert b"os error" not in output.lower(), output[-2000:]
            close_ui(*terminals.pop(role))
            assert {p.name: p.read_bytes() for p in paths[role].iterdir()} == original
        print("PASS: both completed sessions reopen and Start preserves saved evidence without OS error", flush=True)
    finally:
        for pid, fd in terminals.values():
            try:
                os.kill(pid, signal.SIGTERM)
                os.waitpid(pid, 0)
                os.close(fd)
            except (ProcessLookupError, ChildProcessError, OSError):
                pass
        for path in paths.values():
            if path.exists() and not (path / "result.json").exists():
                (path / "STOP").write_text("UI regression cleanup\n")


if __name__ == "__main__":
    main()
