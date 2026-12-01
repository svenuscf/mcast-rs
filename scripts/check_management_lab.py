#!/usr/bin/env python3
"""Functional OOB / in-band / in-band QoS comparison on private Docker networks.

Build mcast-rs:management and Dockerfile.qos-lab first. No ports are published.
Creates its own four containers and two bridges, removed on exit. SSH keys,
PCAPs, queue counters and run artifacts stay in ignored lab-state/. This is a
small functional comparison, not a congestion, clock or 1000-receiver benchmark.
"""
import json
import fcntl
import termios
import os
from pathlib import Path
import re
import struct
import subprocess
import time
import uuid

from docker_lab import docker, read_json
import check_local_prototype as terminal

ROOT = Path(__file__).resolve().parents[1]


def wait(predicate, timeout=40):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(.05)
    raise AssertionError("Timed out in management lab")


def packets(path):
    """Decode Ethernet/IPv4 PCAP independently of application counters."""
    with path.open('rb') as file:
        header = file.read(24)
        endian = '<' if header[:4] == b'\xd4\xc3\xb2\xa1' else '>'
        assert struct.unpack(endian + 'I', header[20:24])[0] == 1
        while record := file.read(16):
            size = struct.unpack(endian + 'IIII', record)[2]
            frame = file.read(size)
            if frame[12:14] == b'\x08\x00' and len(frame) >= 34:
                yield frame[14:]


def main():
    token = uuid.uuid4().hex[:10]
    base = ROOT / 'lab-state' / f'management-{token}'
    base.mkdir(parents=True)
    names = {node: f'mcast-mgmt-{token}-{node}' for node in ('control', 'tx', 'rx1', 'rx2')}
    networks = {kind: f'mcast-mgmt-{token}-{kind}' for kind in ('data', 'oob')}
    created, bridges = [], []
    captures = []
    label = f'io.mcast-rs.management-test={token}'

    def execute(node, *args):
        return docker('exec', names[node], *args).stdout.strip()

    def ip(node, kind):
        return json.loads(docker('inspect', names[node]).stdout)[0]['NetworkSettings']['Networks'][networks[kind]]['IPAddress']

    def key(path):
        subprocess.run(['ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', str(path)], check=True)

    def command(mode, action):
        receipt = execute('control', 'mcast-rs', '--controller-command', f'/work/state-{mode}', action)
        result = wait(lambda: read_json(base / 'control' / f'state-{mode}/processed/{receipt}.json'))
        assert 'Ok' in result['result'], result

    try:
        for network in networks.values():
            docker('network', 'create', '--internal', '--label', label, network)
            bridges.append(network)
        (base / 'control').mkdir()
        key(base / 'control/client-key')
        pub = (base / 'control/client-key.pub').read_text()
        for node, name in names.items():
            folder = base / node
            folder.mkdir(exist_ok=True)
            docker('run', '-d', '--name', name, '--label', label, '--network', networks['data'],
                   '--cap-add', 'NET_ADMIN', '--mount', f'type=bind,src={folder},dst=/work',
                   'mcast-rs:qos-lab')
            created.append(name)
            docker('network', 'connect', networks['oob'], name)
            execute(node, 'ip', 'route', 'add', '224.0.0.0/4', 'dev', 'eth0')
            if node != 'control':
                key(folder / 'host-key')
                (folder / 'authorized_keys').write_text(pub)
        known = []
        for node in ('tx', 'rx1', 'rx2'):
            public = (base / node / 'host-key.pub').read_text().split()
            for kind in networks:
                known.append(f'{ip(node, kind)} {public[0]} {public[1]}')
        (base / 'control/known_hosts').write_text('\n'.join(known) + '\n')
        (base / 'control/ssh_config').write_text('Host *\n IdentityFile /work/client-key\n IdentitiesOnly yes\n UserKnownHostsFile /work/known_hosts\n')
        execute('control', 'sh', '-c', 'mkdir -p /root/.ssh && cp /work/ssh_config /root/.ssh/config && chmod 600 /root/.ssh/config')
        results = []
        for mode in ('oob', 'inband', 'inband-qos', 'bulk'):
            qos = mode in ('inband-qos', 'bulk')
            count = 12000 if mode == 'bulk' else 600
            capacity = '100mbit' if mode == 'bulk' else '1mbit'
            dscp = 16 if qos else 0
            for node in names:
                docker('exec', names[node], 'tc', 'qdisc', 'del', 'dev', 'eth0', 'root', check=False)
                execute(node, 'tc', 'qdisc', 'replace', 'dev', 'eth0', 'root', 'handle', '1:', 'htb', 'default', '10')
                execute(node, 'tc', 'class', 'add', 'dev', 'eth0', 'parent', '1:', 'classid', '1:1', 'htb', 'rate', capacity)
                execute(node, 'tc', 'class', 'add', 'dev', 'eth0', 'parent', '1:1', 'classid', '1:10', 'htb', 'rate', '900kbit', 'ceil', capacity, 'prio', '1')
                execute(node, 'tc', 'class', 'add', 'dev', 'eth0', 'parent', '1:1', 'classid', '1:20', 'htb', 'rate', '100kbit', 'ceil', '200kbit', 'prio', '0')
                if qos:
                    execute(node, 'tc', 'filter', 'add', 'dev', 'eth0', 'protocol', 'ip', 'parent', '1:', 'prio', '1', 'u32', 'match', 'ip', 'tos', '0x40', '0xfc', 'flowid', '1:20')
                if node != 'control':
                    (base / node / 'sshd_config').write_text(f'Port 22\nHostKey /work/host-key\nPidFile /work/sshd.pid\nAuthorizedKeysFile /work/authorized_keys\nStrictModes no\nPermitRootLogin prohibit-password\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nUsePAM yes\nIPQoS {dscp << 2} {dscp << 2}\n')
                    execute(node, '/usr/sbin/sshd', '-f', '/work/sshd_config', '-E', '/work/sshd.log')
            endpoints = []
            for node in ('tx', 'rx1', 'rx2'):
                endpoints.append(dict(id=node, interface='eth0', source=ip(node, 'data'), transport=dict(
                    kind='ssh', host=f'root@{ip(node, "oob" if mode == "oob" else "data")}',
                    executable='mcast-rs', root=f'/work/agent-{mode}')))
            cfg = dict(schema_version=1, state_dir=f'/work/state-{mode}', sender=endpoints[0], receivers=endpoints[1:],
                       stream=dict(group='239.20.20.1', port=5500, ttl=1, payload_bytes=256, pps=3000 if mode == 'bulk' else 200, packets=count, drain_ms=500, dscp=34),
                       rpc_timeout_ms=3000, readiness_timeout_ms=15000,
                       management=dict(poll_ms=100, telemetry_bytes_per_sec=2048, evidence_bytes_per_sec=8192 if mode == 'bulk' else 1024, ssh_dscp=dscp))
            (base / 'control' / f'{mode}.json').write_text(json.dumps(cfg))
            state = base / 'control' / f'state-{mode}'
            for node in ('control', 'rx1'):
                capture = subprocess.Popen(['docker', 'exec', names[node], 'tcpdump', '-Z', 'root', '-U', '-i', 'eth0', '-w', f'/work/{mode}.pcap', 'ip'],
                                           stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
                assert 'listening on' in capture.stderr.readline()
                captures.append(capture)
            execute('control', 'mcast-rs', '--controller-init', f'/work/{mode}.json')
            snapshot = lambda: read_json(state / 'snapshot.json')
            wait(lambda: (s := snapshot()) and all(e['connected'] for e in s['endpoints']))
            if mode == 'oob':
                wrapper = base / 'controller-ui'
                wrapper.write_text(f'#!/bin/sh\nexec docker exec -it {names["control"]} mcast-rs "$@"\n')
                wrapper.chmod(0o755)
                terminal.BIN = wrapper
                pid, fd = terminal.open_ui('--controller-view', '/work/state-oob')
                fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', 24, 80, 0, 0))
                try:
                    def visible(text):
                        output = bytearray()
                        def check():
                            output.extend(terminal.drain(fd, .05))
                            return text in output
                        try:
                            wait(check, timeout=15)
                        finally:
                            (base / 'control' / 'terminal.raw').write_bytes(output)
                    visible(b'CONTROLLER')
                    os.write(fd, b'4')
                    visible(b'MANAGEMENT')
                    os.write(fd, b'\r\x7f\x7f\x7f250\rw')
                    def applied():
                        terminal.drain(fd, .03)
                        return (read_json(state / 'config.json') or {}).get('management', {}).get('poll_ms') == 250
                    wait(applied)
                    cfg['management']['poll_ms'] = 250
                    os.write(fd, b'2')
                    visible(b'Multicast DSCP')
                finally:
                    terminal.close_ui(pid, fd)
                print('PASS real 80x24 TUI: Management edit/apply and multicast DSCP field', flush=True)
            if mode == 'bulk':
                # Apply data loss after SSH authentication; initial handshake packets
                # can use default markings before the session IPQoS takes effect.
                execute('tx', 'tc', 'qdisc', 'add', 'dev', 'eth0', 'parent', '1:10', 'handle', '10:', 'netem', 'loss', '50%')
            command(mode, 'start')
            wait(lambda: (s := snapshot()) and s['state'] == 'RUNNING' and any((e.get('status') or {}).get('sent', 0) > 0 for e in s['endpoints']))
            # Slow telemetry should not delay the independent Pause command.
            started = time.monotonic()
            command(mode, 'pause')
            wait(lambda: (s := read_json(base / 'tx' / f'agent-{mode}/current.json')) and
                 (read_json(base / 'tx' / f'agent-{mode}' / Path(s).name / 'snapshot.json') or {}).get('state') == 'PAUSED')
            pause_seconds = time.monotonic() - started
            assert pause_seconds < 2, pause_seconds
            sample = snapshot()['telemetry_json_bytes']
            measured_at = time.monotonic()
            time.sleep(3)
            elapsed = time.monotonic() - measured_at
            increase = snapshot()['telemetry_json_bytes'] - sample
            # Allow one RPC at the measurement window boundary.
            assert increase <= cfg['management']['telemetry_bytes_per_sec'] * elapsed + 2048, (increase, elapsed)
            command(mode, 'pause')
            done = wait(lambda: (s := snapshot()) and s['state'] == 'COMPLETE' and s, timeout=90)
            assert done['delivery'] == ('FAIL' if mode == 'bulk' else 'COMPLETE'), done
            assert done['overall'] == ('FAIL' if mode == 'bulk' else 'INCONCLUSIVE'), done
            assert done['endpoints'][0]['status']['sent'] == count
            if mode != 'bulk':
                assert all(e['status']['counters']['unique'] == count for e in done['endpoints'][1:])
            command(mode, 'shutdown')
            wait(lambda: snapshot()['state'] == 'SHUTDOWN')
            for node in ('control', 'rx1'):
                execute(node, 'pkill', '-INT', '-x', 'tcpdump')
            for process in captures:
                process.communicate(timeout=5)
            captures.clear()
            data = list(packets(base / 'rx1' / f'{mode}.pcap'))
            multicast = [p for p in data if p[9] == 17 and p[16:20] == bytes([239, 20, 20, 1])]
            report_path = state / 'rounds' / done['run_id'] / 'rx1.result.json'
            report = read_json(report_path)
            sequences = {struct.unpack('!Q', p[(p[0] & 15) * 4 + 8 + 32:][:8])[0] for p in multicast}
            missing = {seq for first, last in report['missing_ranges'] for seq in range(first, last + 1)}
            assert len(multicast) == report['counters']['unique'] and all(p[1] >> 2 == 34 for p in multicast)
            assert set(range(1, count + 1)) - sequences == missing
            if mode == 'bulk':
                assert report_path.stat().st_size > 32768, report_path.stat().st_size
                events = [json.loads(line) for line in (report_path.parent / 'events.jsonl').read_text().splitlines()]
                chunks = [e for e in events if e['event'] == 'EVIDENCE_CHUNK']
                assert len(chunks) > 3
                # All endpoints share one pacing schedule, including each transition.
                for first, second in zip(chunks, chunks[1:]):
                    expected_ms = first['detail']['json_bytes'] / cfg['management']['evidence_bytes_per_sec'] * 1000
                    assert second['time_unix_ms'] - first['time_unix_ms'] >= expected_ms - 100, (first, second)
                assert len(done['endpoints'][1]['status']['missing_ranges']) <= 64
            control = list(packets(base / 'control' / f'{mode}.pcap'))
            ssh = [p for p in control if p[9] == 6 and (22 in struct.unpack('!HH', p[(p[0] & 15) * 4:][:4]))]
            if mode == 'oob':
                assert not ssh, 'OOB SSH appeared on the data interface'
            else:
                assert ssh and any(p[1] >> 2 == dscp for p in ssh)
            queue = execute('control', 'tc', '-s', 'class', 'show', 'dev', 'eth0')
            (base / 'control' / f'{mode}-queues.txt').write_text(queue)
            reserved = re.search(r'class htb 1:20\b.*?Sent (\d+) bytes', queue, re.S)
            assert reserved and (int(reserved[1]) > 0) == qos, queue
            result = dict(mode=mode, delivery=done['delivery'], received=report['counters']['unique'],
                          telemetry_json_bytes=done['telemetry_json_bytes'], evidence_json_bytes=done['evidence_json_bytes'],
                          pause_seconds=round(pause_seconds, 3), data_dscp=34, ssh_data_interface_packets=len(ssh),
                          reserved_queue_bytes=int(reserved[1]), timing=done['timing'])
            results.append(result)
            (base / 'comparison.json').write_text(json.dumps(results, indent=2) + '\n')
            print(f'PASS {mode}: {result}', flush=True)
            for node in ('tx', 'rx1', 'rx2'):
                execute(node, 'sh', '-c', 'kill "$(cat /work/sshd.pid)"')
        print(f'Artifacts: {base}', flush=True)
    finally:
        for name in reversed(created):
            docker('rm', '-f', name, check=False)
        for network in reversed(bridges):
            docker('network', 'rm', network, check=False)
        for capture in captures:
            capture.communicate(timeout=5)
        # Container root writes artifacts; return ownership only inside our folder.
        if base.exists():
            docker('run', '--rm', '--network', 'none', '--mount', f'type=bind,src={base},dst=/results',
                   '--entrypoint', 'chown', 'mcast-rs:qos-lab', '-R', f'{os.getuid()}:{os.getgid()}', '/results', check=False)


if __name__ == '__main__':
    main()
