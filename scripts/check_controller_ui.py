#!/usr/bin/env python3
"""Exercise controller Setup, Start, Pause, Reset and Stop using real PTY keys."""
import fcntl
import os
import pty
import struct
import termios
import time

import controller_lab as lab
import check_local_prototype as terminal


def main():
    terminal.BIN = lab.BIN
    _, cfg, path = lab.create_test("controller-ui", 3000)
    cfg["stream"]["port"] = 5300
    root = lab.boot(cfg, path)
    monitor = None
    pid, fd = terminal.open_ui("--controller-view", root)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))

    def wait(predicate):
        def check():
            state = lab.read_json(root / "snapshot.json")
            return state and predicate(state) and state
        return terminal.wait_for(check, timeout=25, fd=fd)

    try:
        output = terminal.drain(fd)
        assert b"CONTROLLER" in output, output[-2000:]
        os.write(fd, b"2")
        terminal.drain(fd, .2)
        os.write(fd, b"\x1b[B" * 3 + b"\r")
        terminal.drain(fd, .2)
        os.write(fd, b"\x7f" * 3 + b"250\r")
        terminal.drain(fd, .2)
        os.write(fd, b"w")
        terminal.wait_for(lambda: lab.read_json(root / "config.json")["stream"]["pps"] == 250, fd=fd)
        os.write(fd, b"s")
        first = wait(lambda s: s["state"] == "RUNNING" and s["endpoints"][0]["status"]["sent"] > 5)
        monitor_pid, monitor_fd = pty.fork()
        if monitor_pid == 0:
            os.environ["TERM"] = "xterm-256color"
            os.execvp("docker", ["docker", "exec", "-it", lab.NODES["rx1"], "mcast-rs", "--watch-agent", cfg["receivers"][0]["transport"]["root"]])
        monitor = (monitor_pid, monitor_fd)
        fcntl.ioctl(monitor_fd, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
        output = terminal.drain(monitor_fd)
        assert b"RECEIVER" in output and b"Controller managed" in output, output[-2000:]
        os.write(monitor_fd, b"x")
        terminal.drain(monitor_fd, .2)
        agent_dir = lab.DATA / "rx1" / cfg["receivers"][0]["transport"]["root"].removeprefix("/work/")
        assert not (agent_dir / first["run_id"] / "STOP").exists()
        terminal.close_ui(pid, fd)
        pid, fd = terminal.open_ui("--controller-view", root)
        terminal.drain(fd)
        assert lab.read_json(root / "snapshot.json")["state"] == "RUNNING"
        os.write(fd, b"p")
        paused = wait(lambda s: s["state"] == "PAUSED")
        count = paused["endpoints"][0]["status"]["sent"]
        terminal.drain(fd, .4)
        assert lab.read_json(root / "snapshot.json")["endpoints"][0]["status"]["sent"] == count
        os.write(fd, b"p")
        wait(lambda s: s["state"] == "RUNNING")
        os.write(fd, b"r")
        reset = wait(lambda s: s["run_id"] != first["run_id"] and s["state"] == "RUNNING")
        terminal.drain(monitor_fd, .6)
        os.write(monitor_fd, b"3")
        output = terminal.drain(monitor_fd)
        assert reset["run_id"].encode() in output, output[-2000:]
        assert lab.summary(root, first["run_id"])["status"]["overall"] == "ABORTED"
        os.write(fd, b"x")
        done = wait(lambda s: s["state"] == "COMPLETE")
        assert done["run_id"] == reset["run_id"] and done["overall"] == "ABORTED"
        print("PASS: controller TUI Setup, Start, detach/reattach, Pause, Resume, Reset and Stop at 80x24", flush=True)
        print("PASS: receiver monitor follows reset automatically and cannot bypass controller controls", flush=True)
    finally:
        if monitor:
            terminal.close_ui(*monitor)
        terminal.close_ui(pid, fd)
        lab.shutdown(root)


if __name__ == "__main__":
    main()
