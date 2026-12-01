#!/usr/bin/env python3
"""Real terminal tests for endpoint editing and two concurrent sender streams.

Requires controller_lab.py setup. Extra sender/receiver containers are isolated
and removed on exit. All streams keep their own manifests, registries and runs.
"""
import fcntl
import json
import os
from pathlib import Path
import struct
import termios
import time

import controller_lab as lab
import check_local_prototype as terminal
from terminal_screen import Screen


def main():
    lab.owned()
    terminal.BIN = lab.BIN
    prefix = lab.NODES['tx'].removesuffix('-tx')
    created = []
    active = []
    project = None
    opened = None
    screens = {}
    original_drain = terminal.drain
    def drain(fd, duration=.5):
        output = original_drain(fd, duration)
        screens.setdefault(fd, Screen()).feed(output)
        return output
    terminal.drain = drain

    def open_ui(*args):
        nonlocal opened
        opened = terminal.open_ui(*args)
        screens[opened[1]] = Screen()
        fcntl.ioctl(opened[1], termios.TIOCSWINSZ, struct.pack('HHHH', 24, 80, 0, 0))
        return opened[1]

    def close_ui():
        nonlocal opened
        if opened:
            terminal.close_ui(*opened)
            opened = None

    def visible(fd, text):
        output = bytearray()
        def check():
            output.extend(terminal.drain(fd, .05))
            return text.decode() in screens[fd].text()
        try:
            terminal.wait_for(check, timeout=20)
        except Exception:
            print(screens[fd].text())
            raise
        return screens[fd].text().encode()

    def wait(predicate, fd=None, timeout=35):
        return terminal.wait_for(predicate, timeout=timeout, fd=fd)

    def field(fd, previous, selected, value):
        os.write(fd, b'\x1b[B' * (selected - previous) + b'\r')
        terminal.drain(fd, .1)
        os.write(fd, b'\x7f' * 100 + value.encode() + b'\r')
        terminal.drain(fd, .25)
        return selected

    try:
        for node in ('tx2', 'rx3'):
            name = f'{prefix}-{node}'
            folder = lab.DATA / node
            folder.mkdir(parents=True, exist_ok=True)
            assert lab.docker('inspect', name, check=False).returncode != 0, f'Name exists: {name}'
            lab.docker('run', '-d', '--name', name, '--label', lab.LABEL, '--network', lab.NETWORK,
                       '--user', f'{os.getuid()}:{os.getgid()}', '--cap-add', 'NET_ADMIN',
                       '--mount', f'type=bind,src={folder},dst=/work', '--entrypoint', 'sleep', lab.IMAGE, 'infinity')
            created.append(name)
            lab.NODES[node] = name
            lab.docker('exec', '-u', '0', name, 'ip', 'route', 'add', '224.0.0.0/4', 'dev', 'eth0')
        folder, cfg, path = lab.create_test('console-ui', 1800)
        cfg['stream']['port'] = 5600
        cfg['management'] = dict(poll_ms=200, telemetry_bytes_per_sec=65536,
                                 evidence_bytes_per_sec=262144, ssh_dscp=None)
        root = lab.boot(cfg, path)
        active.append(root)
        fd = open_ui('--controller-view', root)
        visible(fd, b'CONTROLLER')
        os.write(fd, b'5')
        screen = visible(fd, b'ENDPOINTS')
        assert b'CONTROL' in screen and b'SENDER' in screen and b'RECEIVER' in screen
        os.write(fd, b'a')
        visible(fd, b'ENDPOINT CONFIGURATION')
        selected = field(fd, 0, 3, lab.NODES['rx3'])
        field(fd, selected, 5, lab.address('rx3'))
        os.write(fd, b'w')
        wait(lambda: len(lab.read_json(path)['receivers']) == 3, fd)
        wait(lambda: len(lab.read_json(root / 'snapshot.json')['endpoints']) == 4 and
             all(e['connected'] for e in lab.read_json(root / 'snapshot.json')['endpoints']), fd)
        os.write(fd, b's')
        wait(lambda: lab.read_json(root / 'snapshot.json')['state'] == 'RUNNING', fd)
        original = lab.read_json(root / 'snapshot.json')['run_id']
        os.write(fd, b'5\x1b[Bd')
        wait(lambda: 'Finish the run' in lab.read_json(root / 'snapshot.json')['message'], fd)
        assert len(lab.read_json(path)['receivers']) == 3
        assert lab.read_json(root / 'snapshot.json')['run_id'] == original
        wait(lambda: lab.read_json(root / 'snapshot.json')['state'] == 'COMPLETE', fd)
        first = lab.read_json(root / 'snapshot.json')
        assert first['delivery'] == 'COMPLETE' and first['expected_receivers'] == 3, first
        assert all(e['status']['counters']['unique'] == 1800 for e in first['endpoints'][1:])
        contact = first['endpoints'][0]['last_contact_unix_ms']
        wait(lambda: lab.read_json(root / 'snapshot.json')['endpoints'][0]['last_contact_unix_ms'] > contact, fd, timeout=12)
        assert lab.read_json(root / 'snapshot.json')['run_id'] == original
        close_ui()
        print('PASS: real 80x24 endpoint roles, Add Receiver, three-receiver delivery, and active-run registry freeze', flush=True)

        project = folder / 'console.json'
        lab.run('--console-create', path, project)
        fd = open_ui('--console', project)
        visible(fd, b'CONTROLLER CONSOLE')
        os.write(fd, b'n')
        visible(fd, b'ADD STREAM / SENDER')
        # New stream starts on field 8; select sender fields from the top.
        os.write(fd, b'\x1b[A' * 8)
        selected = field(fd, 0, 0, 'tx2')
        selected = field(fd, selected, 3, lab.NODES['tx2'])
        field(fd, selected, 5, lab.address('tx2'))
        os.write(fd, b'w')
        wait(lambda: len(lab.read_json(project)['streams']) == 2, fd)
        entries = lab.read_json(project)['streams']
        configs = [lab.read_json(Path(entry['config'])) for entry in entries]
        roots = [Path(c['state_dir']) for c in configs]
        active = roots
        wait(lambda: all((s := lab.read_json(r / 'snapshot.json')) and all(e['connected'] for e in s['endpoints']) for r in roots), fd)
        assert configs[0]['sender']['source'] != configs[1]['sender']['source']
        assert configs[0]['stream']['port'] != configs[1]['stream']['port']
        os.write(fd, b'S')
        wait(lambda: all(lab.read_json(r / 'snapshot.json')['state'] == 'RUNNING' for r in roots), fd)
        run_ids = [lab.read_json(r / 'snapshot.json')['run_id'] for r in roots]
        assert len(set(run_ids)) == 2
        os.write(fd, b'\x1b[Bp')
        wait(lambda: lab.read_json(roots[1] / 'snapshot.json')['state'] == 'PAUSED', fd)
        sent_before = lab.read_json(roots[0] / 'snapshot.json')['endpoints'][0]['status']['sent']
        wait(lambda: lab.read_json(roots[0] / 'snapshot.json')['endpoints'][0]['status']['sent'] > sent_before, fd)
        assert lab.read_json(roots[0] / 'snapshot.json')['run_id'] == run_ids[0]
        assert lab.read_json(roots[1] / 'snapshot.json')['run_id'] == run_ids[1]
        os.write(fd, b'p')
        wait(lambda: all(lab.read_json(r / 'snapshot.json')['state'] == 'COMPLETE' for r in roots), fd)
        for root in roots:
            done = lab.read_json(root / 'snapshot.json')
            assert done['delivery'] == 'COMPLETE' and done['overall'] == 'INCONCLUSIVE', done
            assert all(e['status']['counters']['unique'] == 1800 and e['status']['first_gap_sequence'] is None for e in done['endpoints'][1:])
        print('PASS: two distinct sender namespaces, concurrent independent streams, per-stream pause and 3 receivers per stream', flush=True)
        os.write(fd, b'\r')
        visible(fd, b'1 SENDER')
        os.write(fd, b'2')
        visible(fd, b'SETUP')
        field(fd, 0, 1, str(configs[0]['stream']['port']))
        os.write(fd, b'w')
        wait(lambda: 'UDP port is already assigned' in lab.read_json(roots[1] / 'snapshot.json')['message'], fd)
        assert lab.read_json(Path(entries[1]['config']))['stream']['port'] == configs[1]['stream']['port']
        os.write(fd, b'5')
        visible(fd, b'ENDPOINTS')
        # Remove Rx3 after completion; the old frozen manifest still expects all 3.
        os.write(fd, b'\x1b[B' * 3 + b'd')
        wait(lambda: len(lab.read_json(Path(entries[1]['config']))['receivers']) == 2, fd)
        prior = lab.read_json(roots[1] / 'rounds' / run_ids[1] / 'manifest.json')
        assert len(prior['config']['receivers']) == 3
        assert (roots[1] / 'rounds' / run_ids[1] / 'rx3.result.json').exists()
        assert list((roots[1] / 'registries').glob('*.json'))
        os.write(fd, b'q')
        visible(fd, b'CONTROLLER CONSOLE')
        close_ui()
        print('PASS: remove receiver between runs, preserve full historical registry/results, and return from stream to console', flush=True)
        print(f'Artifacts: {folder}', flush=True)
    finally:
        close_ui()
        for root in active:
            lab.shutdown(root)
        for name in reversed(created):
            info = json.loads(lab.docker('inspect', name).stdout)[0]
            assert info['Config']['Labels'].get('io.mcast-rs.controller-lab') == 'v1'
            lab.docker('rm', '-f', name)


if __name__ == '__main__':
    main()
