#!/usr/bin/env python3
"""Create and exercise an isolated Linux Docker multicast lab.

Run on the Docker host: python3 scripts/docker_lab.py setup|check|prepare|status|down
Build first: docker build -t mcast-rs:prototype .
Uses only its own labeled containers/network; leaves them up after checks.
"""
import json
import os
from pathlib import Path
import subprocess
import struct
import sys
import time
import uuid

ROOT = Path(__file__).resolve().parents[1]
DATA = ROOT / "lab-state"
NETWORK = "mcast-rs-prototype"
NAMES = {"tx": "mcast-rs-tx", "rx": "mcast-rs-rx"}
LABEL = "io.mcast-rs.lab=prototype"
IMAGE = "mcast-rs:prototype"


def docker(*args, check=True):
    return subprocess.run(["docker", *map(str, args)], text=True, capture_output=True, check=check)


def wait_for(predicate, timeout=20):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(0.05)
    raise AssertionError("Timed out waiting for network lab state")


def read_json(path):
    try:
        return json.loads(path.read_text())
    except (FileNotFoundError, json.JSONDecodeError):
        return None


def setup():
    # Refuse name collisions, including our own old lab. Never replace anything.
    assert docker("network", "inspect", NETWORK, check=False).returncode != 0, "Lab network exists; use status or down first"
    for name in NAMES.values():
        assert docker("inspect", name, check=False).returncode != 0, f"Container name exists: {name}"
    docker("network", "create", "--internal", "--label", LABEL, NETWORK)
    for role, name in NAMES.items():
        folder = DATA / role
        folder.mkdir(parents=True, exist_ok=True)
        docker("run", "-d", "--name", name, "--label", LABEL, "--network", NETWORK,
               "--user", f"{os.getuid()}:{os.getgid()}", "--cap-add", "NET_ADMIN",
               "--mount", f"type=bind,src={folder},dst=/work", "--entrypoint", "sleep", IMAGE, "infinity")
        docker("exec", "-u", "0", name, "ip", "route", "add", "224.0.0.0/4", "dev", "eth0")
    status()


def address(role):
    data = json.loads(docker("inspect", NAMES[role]).stdout)[0]
    return data["NetworkSettings"]["Networks"][NETWORK]["IPAddress"]


def status():
    for role, name in NAMES.items():
        print(f"{role}: {name} / eth0 / {address(role)}")
    print(f"Network: {NETWORK} (internal bridge; no published ports)")
    print(f"Artifacts: {DATA}")


def prepare():
    """Prepare a fresh shared session without starting any traffic."""
    check_owned()
    for role in NAMES:
        for path in (DATA / role).glob("runs/*/snapshot.json"):
            state = read_json(path)
            assert state and state["state"] in ("FINALIZED", "ERROR", "ABORTED"), f"Active/incomplete interactive run: {path}"
    session = dict(schema_version=1, run_id=str(uuid.uuid4()), group="239.10.10.1", port=5000,
                   sender_source=address("tx"), payload_bytes=256, packets=10000, pps=200,
                   ttl=1, drain_ms=1000)
    for role, kind in [("tx", "sender"), ("rx", "receiver")]:
        profile = {k: v for k, v in session.items() if k not in ("run_id", "sender_source")}
        profile.update(interface="eth0", source=address(role), role=kind, session=session)
        (DATA / role / f"ready-{kind}.json").write_text(json.dumps(profile, indent=2) + "\n")
        (DATA / role / "session.json").write_text(json.dumps(session, indent=2) + "\n")
    print(f"Prepared fresh interactive session {session['run_id']}: 10000 packets at 200 PPS; no traffic started")


def check_owned():
    for name in NAMES.values():
        info = json.loads(docker("inspect", name).stdout)[0]
        assert info["Config"]["Labels"].get("io.mcast-rs.lab") == "prototype", f"Not our container: {name}"


def case(label, fault=False):
    run = f"{label}-{uuid.uuid4()}"
    count = 1000 if not fault else 400
    session = dict(schema_version=1, run_id=str(uuid.uuid4()), group="239.10.10.1", port=5000,
                   sender_source=address("tx"), payload_bytes=256, packets=count, pps=200,
                   ttl=1, drain_ms=500)
    paths = {}
    for role, kind in [("tx", "sender"), ("rx", "receiver")]:
        profile = {k: v for k, v in session.items() if k not in ("run_id", "sender_source")}
        profile.update(interface="eth0", source=address(role), role=kind, session=session)
        folder = DATA / role
        (folder / f"{run}.json").write_text(json.dumps(profile, indent=2) + "\n")
        paths[role] = folder / run
    docker("exec", "-d", NAMES["rx"], "mcast-rs", "--headless", f"/work/{run}.json", f"/work/{run}")
    ready = wait_for(lambda: (s := read_json(paths["rx"] / "snapshot.json")) and s["state"] in ("LISTENING", "ERROR") and s)
    assert ready["state"] == "LISTENING", ready
    # Capture actual frames arriving at the receiver, independent of app counters.
    capture = subprocess.Popen(["docker", "exec", "-u", "0", NAMES["rx"], "tcpdump", "-Z", "root", "-U", "-i", "eth0",
                                "-w", f"/work/{run}.pcap", "udp", "port", "5000"],
                               stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
    qdisc = False
    try:
        # tcpdump announces the opened capture before traffic starts.
        line = capture.stderr.readline()
        assert "listening on" in line, line
        docker("exec", "-d", NAMES["tx"], "mcast-rs", "--headless", f"/work/{run}.json", f"/work/{run}")
        if fault:
            wait_for(lambda: (s := read_json(paths["tx"] / "snapshot.json")) and s["sent"] >= 30)
            docker("exec", "-u", "0", NAMES["tx"], "tc", "qdisc", "add", "dev", "eth0", "root", "netem", "loss", "100%")
            qdisc = True
            wait_for(lambda: (s := read_json(paths["tx"] / "snapshot.json")) and s["sent"] >= 100)
            stats = docker("exec", "-u", "0", NAMES["tx"], "tc", "-s", "qdisc", "show", "dev", "eth0").stdout
            (DATA / f"{run}-netem.txt").write_text(stats)
            docker("exec", "-u", "0", NAMES["tx"], "tc", "qdisc", "del", "dev", "eth0", "root")
            qdisc = False
        tx = wait_for(lambda: read_json(paths["tx"] / "result.json"))
        assert tx["sent"] == count and tx["delivery"] == "NOT_OBSERVED", tx
        if fault:
            wait_for(lambda: (s := read_json(paths["rx"] / "snapshot.json")) and s["first_gap_sequence"] is not None)
            (paths["rx"] / "FINISH").write_text("sender completion confirmed by lab driver\n")
        rx = wait_for(lambda: read_json(paths["rx"] / "result.json"))
        if fault:
            assert 0 < rx["counters"]["unique"] < count and rx["delivery"] == "FAIL", rx
            assert rx["first_gap_sequence"] is not None and rx["missing_ranges"], rx
        else:
            assert rx["counters"]["unique"] == count and rx["delivery"] == "COMPLETE", rx
            assert rx["first_gap_sequence"] is None and not rx["missing_ranges"], rx
        assert rx["timing"] == "UNQUALIFIED" and rx["overall"] != "PASS"
        print(f"{label}: sent={tx['sent']} received={rx['counters']['unique']} missing={count-rx['counters']['unique']} delivery={rx['delivery']}", flush=True)
        return dict(case=label, run=run, run_id=session["run_id"], tx=address("tx"), rx=address("rx"),
                    sent=tx["sent"], received=rx["counters"]["unique"], missing_ranges=rx["missing_ranges"],
                    first_gap_sequence=rx["first_gap_sequence"], delivery=rx["delivery"], timing=rx["timing"])
    finally:
        if qdisc:
            docker("exec", "-u", "0", NAMES["tx"], "tc", "qdisc", "del", "dev", "eth0", "root", check=False)
        # Only these test workers/capture processes run in our dedicated containers.
        docker("exec", "-u", "0", NAMES["rx"], "pkill", "-INT", "tcpdump", check=False)
        try:
            capture.wait(timeout=3)
        except subprocess.TimeoutExpired:
            capture.terminate()
        for role in paths:
            if paths[role].exists() and not (paths[role] / "result.json").exists():
                (paths[role] / "STOP").write_text("lab case cleanup\n")


def check():
    check_owned()
    results = []
    for label, fault in [("baseline", False), ("loss-window", True)]:
        result = case(label, fault)
        captured = capture_sequences(DATA / "rx" / f"{result['run']}.pcap", result["run_id"])
        report = read_json(DATA / "rx" / result["run"] / "result.json")
        expected_missing = {seq for first, last in report["missing_ranges"] for seq in range(first, last + 1)}
        assert len(captured) == result["received"], "PCAP and receiver unique counts differ"
        assert set(range(1, report["expected_packets"] + 1)) - captured == expected_missing, "PCAP and receiver missing sets differ"
        result.update(capture_unique=len(captured), capture_agrees=True)
        results.append(result)
        print(f"{label}: independent PCAP confirms exact received/missing sequence sets", flush=True)
    (DATA / "summary.json").write_text(json.dumps(results, indent=2) + "\n")
    print(f"Saved {DATA / 'summary.json'}; containers remain available for interactive use.")


def capture_sequences(path, run_id):
    """Read Ethernet/IPv4 PCAP records without adding a packet-analysis dependency."""
    sequences = set()
    with path.open("rb") as stream:
        header = stream.read(24)
        assert len(header) == 24
        endian = {b"\xd4\xc3\xb2\xa1": "<", b"\xa1\xb2\xc3\xd4": ">",
                  b"\x4d\x3c\xb2\xa1": "<", b"\xa1\xb2\x3c\x4d": ">"}[header[:4]]
        assert struct.unpack(endian + "I", header[20:24])[0] == 1, "Expected Ethernet capture"
        while record := stream.read(16):
            assert len(record) == 16
            captured_length = struct.unpack(endian + "IIII", record)[2]
            packet = stream.read(captured_length)
            assert len(packet) == captured_length
            if len(packet) < 42 or packet[12:14] != b"\x08\x00" or packet[23] != 17:
                continue
            payload = packet[14 + (packet[14] & 15) * 4 + 8:]
            if len(payload) >= 40 and payload[:4] == b"MCST" and payload[8:24] == uuid.UUID(run_id).bytes:
                sequences.add(struct.unpack(">Q", payload[32:40])[0])
    return sequences


def down():
    check_owned()
    for name in NAMES.values():
        docker("rm", "-f", name)
    info = json.loads(docker("network", "inspect", NETWORK).stdout)[0]
    assert info["Labels"].get("io.mcast-rs.lab") == "prototype"
    docker("network", "rm", NETWORK)
    print("Removed own lab containers/network; saved artifacts retained")


if __name__ == "__main__":
    action = sys.argv[1] if len(sys.argv) == 2 else ""
    assert action in ("setup", "check", "prepare", "status", "down"), __doc__
    globals()[action]()
