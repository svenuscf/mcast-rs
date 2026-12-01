#!/usr/bin/env python3
"""Stage a fresh two-sender console plus one spare receiver after lab setup.

Refuses to replace an existing console or container. Uses the same lab prefix
and image environment variables as controller_lab.py. No traffic is started.
"""
import copy
import json
import os
from pathlib import Path

import controller_lab as lab


def main():
    lab.owned()
    path = lab.DATA / 'console.json'
    assert not path.exists(), f'Console already exists: {path}'
    prefix = lab.NODES['tx'].removesuffix('-tx')
    for node in ('tx2', 'rx3'):
        name = f'{prefix}-{node}'
        assert lab.docker('inspect', name, check=False).returncode != 0, f'Container already exists: {name}'
        folder = lab.DATA / node
        folder.mkdir(parents=True, exist_ok=True)
        lab.docker('run', '-d', '--name', name, '--label', lab.LABEL, '--network', lab.NETWORK,
                   '--user', f'{os.getuid()}:{os.getgid()}', '--cap-add', 'NET_ADMIN',
                   '--mount', f'type=bind,src={folder},dst=/work', '--entrypoint', 'sleep', lab.IMAGE, 'infinity')
        lab.docker('exec', '-u', '0', name, 'ip', 'route', 'add', '224.0.0.0/4', 'dev', 'eth0')
        lab.NODES[node] = name
    lab.run('--console-create', lab.DATA / 'controller.json', path)
    project = lab.read_json(path)
    first = lab.read_json(lab.DATA / 'controller.json')
    second = copy.deepcopy(first)
    folder = lab.DATA / 'stream-2'
    folder.mkdir()
    second['state_dir'] = str(folder / 'controller')
    second['sender'] = lab.endpoint('tx2', '/work/console-stream-2')
    for endpoint in second['receivers']:
        endpoint['transport']['root'] = '/work/console-stream-2'
    second['stream']['group'] = '239.20.20.2'
    second['stream']['port'] = 5101
    config = folder / 'config.json'
    config.write_text(json.dumps(second, indent=2) + '\n')
    project['streams'].append(dict(id='stream-2', config=str(config)))
    path.write_text(json.dumps(project, indent=2) + '\n')
    lab.run('--console-init', path)
    for entry in project['streams']:
        cfg = lab.read_json(Path(entry['config']))
        lab.wait(Path(cfg['state_dir']), lambda s: s['state'] == 'IDLE' and all(e['connected'] for e in s['endpoints']))
    endpoints = {node: lab.endpoint(node) for node in lab.NODES}
    (lab.DATA / 'endpoints.json').write_text(json.dumps(endpoints, indent=2) + '\n')
    print(f'Console ready; no traffic started: {lab.BIN} --console {path}')
    print(f'Spare receiver: id=rx3 container={lab.NODES["rx3"]} interface=eth0 IPv4={lab.address("rx3")} root=/work/agent-runs')


if __name__ == '__main__':
    main()
