#!/usr/bin/env python3
"""Isolated controller lab: setup | test | recovery | status | down.

Build mcast-rs:controller first. Tests use their own state directories and ports.
No standalone mcast-rs-tx/rx containers are changed.
"""
import copy
import json
import os
import re
from pathlib import Path
import signal
import subprocess
import sys
import time
import uuid

from docker_lab import docker, read_json

ROOT = Path(__file__).resolve().parents[1]
DATA = Path(os.environ.get("MCAST_LAB_DATA", ROOT / "lab-state/controller-lab")).expanduser().resolve()
BIN = DATA / "bin/mcast-rs"
NETWORK = "mcast-rs-controller"
NODES = {"tx": "mcast-rs-ctl-tx", "rx1": "mcast-rs-ctl-rx1", "rx2": "mcast-rs-ctl-rx2"}
PREFIX = os.environ.get("MCAST_LAB_PREFIX")
if PREFIX:
    assert re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_-]{0,48}", PREFIX), "Unsafe lab prefix"
    NETWORK = PREFIX
    NODES = {node: f"{PREFIX}-{node}" for node in NODES}
for extra in filter(None, os.environ.get("MCAST_LAB_EXTRA_NODES", "").split(",")):
    assert re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_-]{0,32}", extra), "Unsafe extra node name"
    NODES[extra] = f"{NODES['tx'].removesuffix('-tx')}-{extra}"
IMAGE = os.environ.get("MCAST_LAB_IMAGE", "mcast-rs:controller")
LABEL = "io.mcast-rs.controller-lab=v1"


def address(node):
    return json.loads(docker("inspect", NODES[node]).stdout)[0]["NetworkSettings"]["Networks"][NETWORK]["IPAddress"]


def endpoint(node, agent_root="/work/agent-runs"):
    return dict(id=node, interface="eth0", source=address(node),
                transport=dict(kind="docker", container=NODES[node], root=agent_root))


def config(state, agent_root="/work/agent-runs", count=10000, port=5100):
    return dict(schema_version=1, state_dir=str(state), sender=endpoint("tx", agent_root),
                receivers=[endpoint("rx1", agent_root), endpoint("rx2", agent_root)],
                stream=dict(group="239.20.20.1", port=port, ttl=1, payload_bytes=256, pps=200, packets=count, drain_ms=500),
                rpc_timeout_ms=2000, readiness_timeout_ms=10000)


def setup():
    assert docker("network", "inspect", NETWORK, check=False).returncode != 0, "Controller lab already exists"
    for name in NODES.values():
        assert docker("inspect", name, check=False).returncode != 0, f"Container name exists: {name}"
    docker("network", "create", "--internal", "--label", LABEL, NETWORK)
    for node, name in NODES.items():
        folder = DATA / node
        folder.mkdir(parents=True, exist_ok=True)
        docker("run", "-d", "--name", name, "--label", LABEL, "--network", NETWORK,
               "--user", f"{os.getuid()}:{os.getgid()}", "--cap-add", "NET_ADMIN",
               "--mount", f"type=bind,src={folder},dst=/work", "--entrypoint", "sleep", IMAGE, "infinity")
        docker("exec", "-u", "0", name, "ip", "route", "add", "224.0.0.0/4", "dev", "eth0")
    (DATA / "bin").mkdir(exist_ok=True)
    exporter = "mcast-rs-controller-export"
    docker("create", "--name", exporter, "--network", "none", "--entrypoint", "/bin/true", IMAGE)
    try:
        docker("cp", f"{exporter}:/usr/local/bin/mcast-rs", BIN)
    finally:
        docker("rm", exporter)
    (DATA / "controller.json").write_text(json.dumps(config(DATA / "controller"), indent=2) + "\n")
    status()


def status():
    for node, name in NODES.items():
        print(f"{node}: {name} eth0 {address(node)}")
    print(f"Controller: {BIN} --controller {DATA / 'controller.json'}")


def owned():
    for name in NODES.values():
        info = json.loads(docker("inspect", name).stdout)[0]
        assert info["Config"]["Labels"].get("io.mcast-rs.controller-lab") == "v1"


def run(*args):
    return subprocess.check_output([str(BIN), *map(str, args)], text=True).strip()


def wait(root, predicate, timeout=25):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = read_json(root / "snapshot.json")
        if value and predicate(value):
            return value
        time.sleep(.05)
    raise AssertionError(f"Timeout at {root}: {read_json(root / 'snapshot.json')}")


def command(root, action):
    request = run("--controller-command", root, action)
    path = root / "processed" / f"{request}.json"
    deadline = time.monotonic() + 10
    while not path.exists() and time.monotonic() < deadline:
        time.sleep(.03)
    receipt = read_json(path)
    assert receipt and "Ok" in receipt["result"], receipt


def create_test(name, count=600):
    folder = DATA / "tests" / f"{name}-{uuid.uuid4()}"
    folder.mkdir(parents=True)
    cfg = config(folder / "state", f"/work/test-agents/{folder.name}", count, 5200)
    path = folder / "config.json"
    return folder, cfg, path


def boot(cfg, path):
    path.write_text(json.dumps(cfg, indent=2))
    root = Path(run("--controller-init", path))
    wait(root, lambda s: s["state"] == "IDLE" and all(e["connected"] for e in s["endpoints"]))
    return root


def summary(root, run_id):
    return read_json(root / "rounds" / run_id / "summary.json")


def shutdown(root):
    try:
        command(root, "shutdown")
        wait(root, lambda s: s["state"] == "SHUTDOWN")
    except Exception:
        print(f"Cleanup requires attention: {root}", file=sys.stderr)
        raise


def check():
    owned()
    _, cfg, path = create_test("lifecycle")
    root = boot(cfg, path)
    try:
        command(root, "start")
        active = wait(root, lambda s: s["state"] == "RUNNING" and s["endpoints"][0]["status"] and s["endpoints"][0]["status"]["sent"] > 10)
        first = active["run_id"]
        command(root, "pause")
        paused = wait(root, lambda s: s["state"] == "PAUSED")
        sent = paused["endpoints"][0]["status"]["sent"]
        time.sleep(.5)
        again = read_json(root / "snapshot.json")
        assert again["endpoints"][0]["status"]["sent"] == sent, again
        assert all(e["status"]["first_gap_sequence"] is None for e in again["endpoints"])
        command(root, "pause")
        complete = wait(root, lambda s: s["state"] == "COMPLETE")
        assert complete["delivery"] == "COMPLETE" and complete["overall"] != "PASS", complete
        assert all(e["status"]["counters"]["unique"] == 600 for e in complete["endpoints"][1:])
        events = [json.loads(line) for line in (root / "rounds" / first / "events.jsonl").read_text().splitlines()]
        names = [e["event"] for e in events]
        assert names.index("READINESS_BARRIER_PASSED") < names.index("SENDER_GO_ACK")
        assert next(e for e in events if e["event"] == "READINESS_BARRIER_PASSED")["detail"]["receivers"] == ["rx1", "rx2"]
        print("PASS: two-receiver readiness, coordinated pause/resume, automatic finalization, complete evidence", flush=True)

        command(root, "start")
        active = wait(root, lambda s: s["run_id"] != first and s["state"] == "RUNNING")
        interrupted = active["run_id"]
        command(root, "reset")
        restarted = wait(root, lambda s: s["run_id"] != interrupted and s["state"] in ("PREPARING", "RUNNING"))
        reset_id = restarted["run_id"]
        assert summary(root, interrupted)["status"]["overall"] == "ABORTED"
        done = wait(root, lambda s: s["run_id"] == reset_id and s["state"] == "COMPLETE")
        assert done["delivery"] == "COMPLETE" and reset_id != interrupted
        assert all(e["status"]["first_gap_sequence"] is None for e in done["endpoints"])
        print("PASS: reset closes old run, retains evidence, restarts all endpoints with a fresh UUID", flush=True)

        command(root, "start")
        wait(root, lambda s: s["state"] == "RUNNING")
        command(root, "stop")
        stopped = wait(root, lambda s: s["state"] == "COMPLETE")
        assert stopped["overall"] == "ABORTED", stopped
        print("PASS: coordinated stop retains partial results at every endpoint", flush=True)
    finally:
        shutdown(root)

    _, bad, badpath = create_test("barrier", 100)
    bad["receivers"][1]["interface"] = "missing-interface"
    badpath.write_text(json.dumps(bad))
    badroot = Path(run("--controller-init", badpath))
    wait(badroot, lambda s: s["state"] == "IDLE" and any(e["error"] for e in s["endpoints"]))
    try:
        command(badroot, "start")
        failed = wait(badroot, lambda s: s["state"] in ("COMPLETE", "ERROR") and s["run_id"])
        assert failed["overall"] != "PASS" and failed["endpoints"][0]["status"]["sent"] == 0, failed
        agentdir = DATA / "tx" / "test-agents" / badpath.parent.name / failed["run_id"]
        assert not (agentdir / "GO").exists()
        print("PASS: missing required receiver prevents sender release (zero packets sent)", flush=True)
    finally:
        shutdown(badroot)

    _, cfg, path = create_test("tail-loss", 400)
    root = boot(cfg, path)
    impaired = False
    try:
        command(root, "start")
        wait(root, lambda s: s["endpoints"][0]["status"] and s["endpoints"][0]["status"]["sent"] >= 100)
        docker("exec", "-u", "0", NODES["tx"], "tc", "qdisc", "add", "dev", "eth0", "root", "netem", "loss", "100%")
        impaired = True
        done = wait(root, lambda s: s["state"] == "COMPLETE")
        assert done["delivery"] == "FAIL", done
        for e in done["endpoints"][1:]:
            assert e["status"]["missing_ranges"][-1][1] == 400, e
        print("PASS: lost final packets detected automatically at both receivers without a multicast end marker", flush=True)
    finally:
        if impaired:
            docker("exec", "-u", "0", NODES["tx"], "tc", "qdisc", "del", "dev", "eth0", "root")
        shutdown(root)
    print(f"Controller tests saved under {DATA / 'tests'}")


def down():
    owned()
    for name in NODES.values():
        docker("rm", "-f", name)
    docker("network", "rm", NETWORK)


def recovery():
    owned()
    _, cfg, path = create_test("recovery", 3000)
    root = boot(cfg, path)
    try:
        command(root, "start")
        active = wait(root, lambda s: s["state"] == "RUNNING" and s["endpoints"][0]["status"]["sent"] > 10)
        original_run = active["run_id"]
        pid = read_json(root / "worker.pid.json")
        args = Path(f"/proc/{pid}/cmdline").read_bytes()
        assert b"--controller-worker" in args and str(root).encode() in args
        os.kill(pid, signal.SIGKILL)
        run("--controller-init", path)
        done = wait(root, lambda s: s["state"] == "COMPLETE")
        assert done["run_id"] == original_run and done["overall"] == "ABORTED", done
        assert len(list((root / "rounds").iterdir())) == 1
        assert "recovery" in summary(root, original_run)["abort_reason"].lower()
        print("PASS: controller crash recovery stops the interrupted run and saves evidence without replaying traffic", flush=True)
    finally:
        shutdown(root)


if __name__ == "__main__":
    action = sys.argv[1] if len(sys.argv) == 2 else ""
    assert action in ("setup", "test", "recovery", "status", "down"), __doc__
    globals()["check" if action == "test" else action]()
