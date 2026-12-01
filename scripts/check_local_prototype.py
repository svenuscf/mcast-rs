#!/usr/bin/env python3
"""Exercise the real terminal UI and detached multicast worker on IPv4 loopback.

Run `cargo build --locked` first, then `python3 scripts/check_local_prototype.py`.
Requires a Unix PTY and local UDP permissions. Artifacts remain under runs/.
This checks local lifecycle behavior, not distributed timing or performance.
"""
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import signal
import socket
import struct
import subprocess
import termios
import time
import uuid

ROOT = Path(__file__).resolve().parents[1]
BIN = ROOT / "target/debug/mcast-rs"


def wait_for(predicate, timeout=10, fd=None):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        # A PTY has a small output buffer. Keep consuming full-panel redraws
        # while waiting, as a real terminal would, so rendering cannot block keys.
        if fd is not None:
            drain(fd, 0.02)
        value = predicate()
        if value:
            return value
        time.sleep(0.05)
    raise AssertionError("Timed out waiting for prototype state")


def read_json(path):
    try:
        return json.loads(path.read_text())
    except (FileNotFoundError, json.JSONDecodeError):
        return None


def completion_timeout(profile):
    # Hosted macOS timer coalescing can stretch pacing well beyond the nominal
    # count/PPS duration. This is a functional delivery check, not a pacing
    # qualification. Keep all packet/loss assertions and bound the wait.
    nominal = profile["packets"] / profile["pps"]
    return max(15, nominal * 5 + profile["drain_ms"] / 1000 + 5)


def open_ui(*args):
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(ROOT)
        os.environ["TERM"] = "xterm-256color"
        os.execv(str(BIN), [str(BIN), *map(str, args)])
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 140, 0, 0))
    return pid, fd


def drain(fd, duration=0.5):
    output = bytearray()
    end = time.monotonic() + duration
    while time.monotonic() < end:
        if select.select([fd], [], [], 0.05)[0]:
            try:
                data = os.read(fd, 65536)
            except OSError:
                break
            if not data:
                break
            output.extend(data)
            if b"\x1b[6n" in data:
                os.write(fd, b"\x1b[1;1R")
    return bytes(output)


def close_ui(pid, fd):
    os.write(fd, b"q")
    drain(fd)
    wait_for(lambda: os.waitpid(pid, os.WNOHANG)[0])
    os.close(fd)


def main():
    interfaces = subprocess.check_output([BIN, "--interfaces"], text=True).splitlines()
    loopback = next(line.split("\t")[0] for line in interfaces if line.endswith("\t127.0.0.1"))
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    test_dir = ROOT / "runs" / f"lifecycle-{uuid.uuid4()}"
    test_dir.mkdir(parents=True)
    profile = dict(schema_version=1, group="239.255.42.99", port=port,
                   interface=loopback, source="127.0.0.1", ttl=1,
                   payload_bytes=256, pps=100, packets=400, drain_ms=500)
    profile_path = test_dir / "profile.json"
    profile_path.write_text(json.dumps(profile))
    before = set((ROOT / "runs").glob("*/manifest.json"))
    pid, fd = open_ui("--profile", profile_path)
    output = drain(fd)
    assert b"unqualified" in output, output[-2000:]
    os.write(fd, b"2")
    drain(fd, 0.2)
    # Edit PPS through the form, not just through JSON.
    os.write(fd, b"\x1b[B" * 5)
    drain(fd, 0.2)
    os.write(fd, b"\r")
    drain(fd, 0.2)
    os.write(fd, b"\x7f" * 3 + b"200\r")
    drain(fd, 0.2)
    os.write(fd, b"s")
    manifest_path = wait_for(lambda: next(iter(set((ROOT / "runs").glob("*/manifest.json")) - before), None))
    run_dir = manifest_path.parent
    assert read_json(manifest_path)["profile"]["pps"] == 200
    wait_for(lambda: (s := read_json(run_dir / "snapshot.json")) and s["sent"] > 0)
    os.write(fd, b"p")
    paused = wait_for(lambda: (s := read_json(run_dir / "snapshot.json")) and s["state"] == "PAUSED" and s, fd=fd)
    output = drain(fd, 0.4)
    assert read_json(run_dir / "snapshot.json")["sent"] == paused["sent"]
    assert paused["first_gap_sequence"] is None
    close_ui(pid, fd)
    # Pausing must persist while detached; attaching must not implicitly resume.
    assert read_json(run_dir / "snapshot.json")["state"] == "PAUSED"
    pid, fd = open_ui("--attach", run_dir)
    output = drain(fd)
    assert b"PAUSED" in output
    os.write(fd, b"s")
    wait_for(lambda: (s := read_json(run_dir / "snapshot.json")) and s["state"] == "RUNNING", fd=fd)
    close_ui(pid, fd)
    result = wait_for(lambda: read_json(run_dir / "result.json"),
                      timeout=completion_timeout(read_json(manifest_path)["profile"]))
    assert result["sent"] == 400 and result["counters"]["unique"] == 400, result
    assert result["delivery"] == "COMPLETE" and result["overall"] == "INCONCLUSIVE", result
    assert result["pause_count"] == 1 and result["first_gap_sequence"] is None, result
    pid, fd = open_ui("--attach", run_dir)
    output = drain(fd)
    assert b"COMPLETE" in output, output[-2000:]
    close_ui(pid, fd)
    print("PASS: TUI edit, multicast, pause/detach/reattach/resume, no sequence gaps")

    # Reopening completed network sessions must restore the result, not attempt
    # mkdir again and surface OS error 17. These are explicitly UI-only fixtures;
    # no network worker should be launched and no saved evidence may change.
    for role in ["sender", "receiver"]:
        run_id = str(uuid.uuid4())
        session = dict(schema_version=1, run_id=run_id, group=profile["group"], port=profile["port"],
                       sender_source="127.0.0.1", payload_bytes=256, packets=400,
                       pps=100, ttl=1, drain_ms=500)
        saved_profile = dict(profile, role=role, session=session)
        folder = ROOT / "runs" / run_id
        folder.mkdir()
        manifest = dict(schema_version=1, run_id=run_id, profile=saved_profile)
        fixture = dict(result, run_id=run_id, role=role,
                       scope="UI-only completed-session regression fixture; not a network measurement")
        (folder / "manifest.json").write_text(json.dumps(manifest))
        (folder / "snapshot.json").write_text(json.dumps(fixture))
        (folder / "result.json").write_text(json.dumps(fixture))
        saved_path = test_dir / f"completed-{role}.json"
        saved_path.write_text(json.dumps(saved_profile))
        original = {p.name: p.read_bytes() for p in folder.iterdir()}
        pid, fd = open_ui("--profile", saved_path)
        output = drain(fd)
        assert b"COMPLETE" in output, output[-2000:]
        assert b"Session closed" in output, output[-2000:]
        os.write(fd, b"s")
        output = drain(fd)
        assert b"os error" not in output.lower(), output[-2000:]
        close_ui(pid, fd)
        assert {p.name: p.read_bytes() for p in folder.iterdir()} == original
    print("PASS: completed sender/receiver sessions reopen without OS error or evidence changes")

    # Reset from the TUI, then detach immediately: the worker must own restart.
    profile["packets"] = 400
    profile_path.write_text(json.dumps(profile))
    before = set((ROOT / "runs").glob("*/manifest.json"))
    pid, fd = open_ui("--profile", profile_path)
    drain(fd)
    os.write(fd, b"s")
    reset_manifest = wait_for(lambda: next(iter(set((ROOT / "runs").glob("*/manifest.json")) - before), None))
    reset_dir = reset_manifest.parent
    wait_for(lambda: (s := read_json(reset_dir / "snapshot.json")) and s["sent"] > 0, fd=fd)
    os.write(fd, b"r")
    # A single read cycle handles r before q; close_ui allows the next event.
    drain(fd, 0.1)
    close_ui(pid, fd)
    next_dir = Path(wait_for(lambda: read_json(reset_dir / "next_run.json")))
    previous = read_json(reset_dir / "result.json")
    assert previous["stop_reason"] == "RESET" and previous["sent"] < 400, previous
    assert read_json(next_dir / "manifest.json")["run_id"] != previous["run_id"]
    new_result = wait_for(lambda: read_json(next_dir / "result.json"),
                          timeout=completion_timeout(read_json(next_dir / "manifest.json")["profile"]))
    assert new_result["sent"] == 400 and new_result["counters"]["unique"] == 400, new_result
    assert new_result["first_gap_sequence"] is None and new_result["pause_count"] == 0, new_result
    pid, fd = open_ui("--attach", reset_dir)
    output = drain(fd)
    assert b"COMPLETE" in output, output[-2000:]
    close_ui(pid, fd)
    print("PASS: reset restarts at sequence 1 with a new run ID while retaining old evidence")

    # Abort a separate, longer run; it must preserve partial results.
    profile["packets"] = 10000
    profile_path.write_text(json.dumps(profile))
    abort_dir = test_dir / "aborted"
    child = subprocess.Popen([BIN, "--headless", profile_path, abort_dir], stdout=subprocess.DEVNULL)
    try:
        wait_for(lambda: (s := read_json(abort_dir / "snapshot.json")) and s["sent"] > 0)
        (abort_dir / "STOP").write_text("lifecycle check\n")
        child.wait(timeout=5)
        result = read_json(abort_dir / "result.json")
        assert result["state"] == "ABORTED" and result["overall"] == "ABORTED", result
        assert result["sent"] < profile["packets"] and result["missing_ranges"], result
    finally:
        if child.poll() is None:
            child.send_signal(signal.SIGTERM)
            child.wait(timeout=5)
    print("PASS: explicit abort retains partial evidence and never reports PASS")
    print(f"Evidence: {test_dir.relative_to(ROOT)}, {run_dir.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
