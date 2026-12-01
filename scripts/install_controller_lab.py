#!/usr/bin/env python3
"""Install an exported BIN.next in the owned controller lab without stopping runs.

Moves old executable inodes to unique backup names so existing processes and
their current_exe paths remain usable. Does not touch the standalone lab.
"""
import hashlib
import json
import uuid
import controller_lab as lab


def main():
    lab.owned()
    candidate = lab.BIN.with_name("mcast-rs.next")
    assert candidate.is_file()
    token = uuid.uuid4().hex[:12]
    expected = hashlib.sha256(candidate.read_bytes()).hexdigest()
    for name in lab.NODES.values():
        temporary = f"/usr/local/bin/mcast-rs.next-{token}"
        previous = f"/usr/local/bin/mcast-rs.before-{token}"
        lab.docker("cp", candidate, f"{name}:{temporary}")
        script = f"set -eu; mv /usr/local/bin/mcast-rs {previous}; if ! mv {temporary} /usr/local/bin/mcast-rs; then mv {previous} /usr/local/bin/mcast-rs; exit 1; fi"
        lab.docker("exec", "-u", "0", name, "sh", "-c", script)
        actual = lab.docker("exec", name, "sha256sum", "/usr/local/bin/mcast-rs").stdout.split()[0]
        assert actual == expected, name
    backup = lab.BIN.with_name(f"mcast-rs.before-{token}")
    lab.BIN.rename(backup)
    candidate.rename(lab.BIN)
    (lab.DATA / "deployment.json").write_text(json.dumps(dict(sha256=expected, backup=str(backup), containers=list(lab.NODES.values())), indent=2) + "\n")
    print(f"Installed controller build {expected}; existing processes retained", flush=True)


if __name__ == "__main__":
    main()
