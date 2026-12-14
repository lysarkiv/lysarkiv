# Verify health and watchdogs

Run these from the checkout being verified, on macOS, without sudo:

```sh
# Build once, outside the phase budgets. cargo xtask's --locked alias
# builds this same binary, but direct calls avoid Cargo lock/build delays.
cargo build --locked -p xtask
health="$PWD/target/debug/xtask"
"$health" verify-health preflight || exit "$?"

# Example budgets in seconds; tune these to the machine and workload.
"$health" verify-health run tests --seconds 1200 -- \
  cargo test --release --locked --workspace --no-fail-fast || exit "$?"
"$health" verify-health run corpus --seconds 1200 -- \
  cargo xtask raw-corpus --offline || exit "$?"
"$health" verify-health run demo --seconds 900 -- \
  cargo xtask control-demo || exit "$?"
```

`cargo xtask verify-health preflight` and
`cargo xtask verify-health run NAME --seconds N -- COMMAND ARGS...` are
equivalent after the xtask build. With a custom `CARGO_TARGET_DIR`, use its
`debug/xtask` instead. Build time is not included in the watchdog until
the tool itself starts. A phase command inherits stdin/stdout/stderr, so
normal verify logs and demo step lines reach the caller's log. A script
using `tee` must enable `set -o pipefail` to retain failure codes.
Wrap individual test binaries the same way when the script runs them
directly; wrapping `cargo test` gives the whole suite one budget.

## Preflight scope and checks

The scope is the current directory (run at the checkout root). Only
actual app/demo executables are candidates, not Cargo commands that
mention their names. A candidate is a leftover if `lsof` shows its cwd or
executable under this checkout. A matching app/demo process in **any**
checkout fails the check as kernel-stuck if it is in state `U` on two
`ps` samples 750 ms apart (same PID and command), since that can mean a
shared disk problem. `U` on a single sample is routine during short disk
reads and page faults, and `E` alone only means exiting, so neither counts.
The second sample is taken only when the first shows `U`. The checkout
scoping always runs, and both kinds of finding are reported together. A
stuck process in this checkout is listed under both labels.
Healthy processes in other worktrees are ignored.
The scope and ignored count are printed. Preflight never kills a
leftover or another lane's processes.

Process inspection, `diskutil list`, stat of `/Volumes/*`, and the last
hour's kernel I/O log run concurrently within a shared ten-second
deadline. Volume names are printed **before** stat, so a timeout identifies
the suspect mount. `IOSCSIBlockCommandsDevice` I/O errors and
`AppleUSBXHCI` aborts fail preflight; original kernel records keep their
device/port identifiers, and the disk list maps disk identifiers to devices.
Missing commands, denied kernel-log access and timed-out probes are
explicit failures, not healthy defaults. Nothing requires sudo.

## Phase expiry and exit codes

At the deadline the tool prints `HUNG: NAME`. Bounded diagnostics then
print app/demo processes (plus every process in the owned group), kernel
I/O errors since the phase began (rounded back to the preceding second),
and a disk/device map. Diagnostic commands have a shared two-second
deadline. The tool then sends TERM and, after 100 ms, KILL to **only the
new process group it created for the phase**. It does not wait for an
unkillable kernel-stuck child. Return can take about 2.3 seconds beyond
the phase budget, but the HUNG line is emitted at expiry. Children that
deliberately create a new session/process group cannot be killed this way.
INT, TERM and HUP sent to the wrapper also stop its owned group, rather
than leaving an app behind when a verify is interrupted.

Demo steps print `step NAME: START` and `step NAME: END N s` from the
shared runner, including nested names and ends on ordinary errors. The
last START without an END identifies the step underway at a hang. END
means the step ended, not necessarily that it passed.

| Code | Meaning |
|---|---|
| 0 | Healthy preflight or successful phase |
| 78 | Unhealthy preflight (inspect the named probe and device records) |
| 124 | Watchdog expired; `HUNG: NAME` and diagnostics were logged |
| 125 | Tool/usage error (including inability to start a phase) |
| Other | Phase exit code, or 128 + signal number |

A command can itself return 78, 124 or 125; the START/END versus HUNG
messages distinguish that from the tool's own result. Do not retry a
kernel-stuck run until its disk problem has been investigated. Preflight
and watchdogs diagnose; they cannot repair hardware or kill a kernel I/O
wait.
