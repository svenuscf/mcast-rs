# Continuous integration

GitHub Actions runs `.github/workflows/ci.yml` for pushes to main, pull requests
and manual dispatch. The workflow has read-only repository permissions and pins
official checkout/artifact actions to commit SHAs. It needs no lab SSH access or
repository secrets.

Linux and macOS jobs install stable Rust, check formatting and Clippy with
warnings denied, run Rust tests, build the app and exercise actual multicast
loopback plus the terminal lifecycle. The Linux Docker job builds the production
image and tests:

- readiness before GO, delivery and complete evidence at every expected receiver;
- pause/resume, reset, coordinated stop and controller crash recovery;
- a missing required receiver preventing transmission and injected tail loss;
- terminal detach/reattach and read-only endpoint monitors;
- adding a third receiver through the UI and rejecting registry changes mid-run;
- adding a second sender/stream through the console, concurrent independent
  runs, per-stream pause and three receivers per stream;
- rejecting duplicate UDP ports and preserving old registries/results after a
  receiver is removed between tests.

Tests create private Docker networks with no published ports and touch only
owned lab containers. Diagnostic manifests, event logs, receipts and results are
retained as seven-day workflow artifacts, including on failure. Cleanup runs
regardless of test outcome. CI success means software checks passed; it does not
mean the original 1,000-receiver/10 ms acceptance requirement passed.

To repeat Linux integration locally on a fresh lab prefix:

```sh
export MCAST_LAB_PREFIX=mcast-rs-ci-local
export MCAST_LAB_IMAGE=mcast-rs:ci-local
docker build -t "$MCAST_LAB_IMAGE" .
python3 scripts/controller_lab.py setup
python3 scripts/controller_lab.py test
python3 scripts/check_controller_ui.py
python3 scripts/check_console_ui.py
python3 scripts/controller_lab.py recovery
python3 scripts/controller_lab.py down
```

Use `MCAST_LAB_DATA` to select a separate state directory when keeping multiple
lab prefixes in one checkout. `MCAST_LAB_EXTRA_NODES=tx2,rx3` includes the staged
spare nodes in installer/status/cleanup operations.

Code quality and host-local checks:

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo build --locked
python3 scripts/check_local_prototype.py
```

The separate `check_management_lab.py` remains available for deeper SSH/path/QoS
experiments. It generates ephemeral SSH keys and PCAPs under ignored lab-state;
these artifacts are not part of the normal public CI upload.
