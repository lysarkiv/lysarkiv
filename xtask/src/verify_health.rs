//! Bounded, unprivileged Studio checks and phase watchdogs (#310).

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const PREFLIGHT_FAILED: i32 = 78;
const STUCK_CONFIRM_DELAY: Duration = Duration::from_millis(750);
const HUNG: i32 = 124;
const TOOL_FAILED: i32 = 125;
const PROBE_BUDGET: Duration = Duration::from_secs(10);
const DIAGNOSTIC_BUDGET: Duration = Duration::from_secs(2);
const IO_PREDICATE: &str = "process == \"kernel\" AND \
    ((eventMessage CONTAINS \"IOSCSIBlockCommandsDevice\" AND eventMessage CONTAINS \"I/O error\") \
    OR (eventMessage CONTAINS \"AppleUSBXHCI\" AND eventMessage CONTAINS[c] \"abort\"))";

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

static INTERRUPTED: AtomicI32 = AtomicI32::new(0);

extern "C" fn interrupted(signal: i32) {
    INTERRUPTED.store(signal, Ordering::Relaxed);
}

pub fn main(args: &[String]) -> i32 {
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // Only the standalone CLI installs handlers, not library-style tests.
        if unsafe { libc::signal(signal, interrupted as *const () as libc::sighandler_t) }
            == libc::SIG_ERR
        {
            eprintln!(
                "verify-health: install signal handler: {}",
                io::Error::last_os_error()
            );
            return TOOL_FAILED;
        }
    }
    match dispatch(args) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("verify-health: {error}");
            let signal = INTERRUPTED.load(Ordering::Relaxed);
            if signal == 0 {
                TOOL_FAILED
            } else {
                128 + signal
            }
        }
    }
}

fn dispatch(args: &[String]) -> Result<i32> {
    match args {
        [command] if command == "preflight" => {
            if !cfg!(target_os = "macos") {
                return Err("preflight requires macOS (diskutil, log and lsof)".into());
            }
            let root = std::env::current_dir()?.canonicalize()?;
            preflight(&root)
        }
        [
            command,
            phase,
            seconds,
            budget,
            separator,
            program,
            rest @ ..,
        ] if command == "run" && seconds == "--seconds" && separator == "--" => {
            let budget: u32 = budget.parse()?;
            if budget == 0 || phase.is_empty() {
                return Err("phase must be named and --seconds must be positive".into());
            }
            watchdog(phase, Duration::from_secs(u64::from(budget)), &mut {
                let mut command = Command::new(program);
                command.args(rest);
                command
            })
        }
        _ => {
            Err("usage: verify-health preflight | run PHASE --seconds N -- COMMAND [ARG...]".into())
        }
    }
}

/// Files, not pipes: an unkillable child must not keep a reader/join blocked.
struct Capture {
    path: PathBuf,
    file: File,
}

impl Capture {
    fn new() -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "pwl-health-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        Ok(Self { path, file })
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_file(&self.path) {
            eprintln!("verify-health: remove {}: {error}", self.path.display());
        }
    }
}

struct Probe {
    output: String,
    status: Option<ExitStatus>,
}

impl Probe {
    fn checked(self, name: &str) -> Result<String> {
        match self.status {
            Some(status) if status.success() => Ok(self.output),
            Some(status) => Err(format!("{name}: {status}\n{}", self.output).into()),
            None => {
                Err(format!("{name}: did not answer within its budget\n{}", self.output).into())
            }
        }
    }
}

fn wait(child: &mut Child, deadline: Instant) -> io::Result<Option<ExitStatus>> {
    loop {
        if INTERRUPTED.load(Ordering::Relaxed) != 0 {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "verify interrupted",
            ));
        }
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(None);
        }
        thread::sleep(remaining.min(Duration::from_millis(20)));
    }
}

fn signal_group(pid: u32, signal: i32) {
    // Every child is spawned with process_group(0), so only this child's
    // private group is addressed, never the caller's or another lane's.
    let result = unsafe { libc::kill(-(pid as i32), signal) };
    if result != 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESRCH) {
            eprintln!("verify-health: signal {signal} to group {pid}: {error}");
        }
    }
}

fn stop(mut child: Child) {
    signal_group(child.id(), libc::SIGTERM);
    thread::sleep(Duration::from_millis(100));
    signal_group(child.id(), libc::SIGKILL);
    // A kernel-stuck process cannot be reaped yet. Never wait for it on
    // the watchdog thread; report it and let the wrapper exit.
    thread::spawn(move || {
        if let Err(error) = child.wait() {
            eprintln!("verify-health: reap child: {error}");
        }
    });
}

fn probe(command: &mut Command, deadline: Instant) -> Result<Probe> {
    let capture = Capture::new()?;
    let mut child = command
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(capture.file.try_clone()?)
        .stderr(capture.file.try_clone()?)
        .spawn()?;
    let status = match wait(&mut child, deadline) {
        Ok(status) => status,
        Err(error) => {
            stop(child);
            return Err(error.into());
        }
    };
    if status.is_none() {
        stop(child);
    }
    Ok(Probe {
        output: fs::read_to_string(&capture.path)?,
        status,
    })
}

fn kernel_log(last: &str) -> Command {
    let mut command = Command::new("/usr/bin/log");
    command.args([
        "show",
        "--last",
        last,
        "--style",
        "ndjson",
        "--predicate",
        IO_PREDICATE,
    ]);
    command
}

fn io_errors(output: &str) -> Vec<&str> {
    output
        .lines()
        .filter(|line| {
            (line.contains("IOSCSIBlockCommandsDevice") && line.contains("I/O error"))
                || (line.contains("AppleUSBXHCI") && line.to_lowercase().contains("abort"))
        })
        .collect()
}

#[derive(Debug)]
struct Process {
    pid: u32,
    state: String,
    command: String,
    line: String,
}

fn processes(output: &str) -> Vec<Process> {
    output
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pid = fields.next()?.parse().ok()?;
            let state = fields.next()?.to_owned();
            fields.next()?; // elapsed
            let command = fields.collect::<Vec<_>>().join(" ");
            Some(Process {
                pid,
                state,
                command,
                line: line.to_owned(),
            })
        })
        .collect()
}

fn app_process(command: &str) -> bool {
    let mut args = command.split_whitespace();
    let executable = Path::new(args.next().unwrap_or(""))
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    executable.starts_with("photo_workflow")
        || executable.starts_with("photo-workflow-desktop")
        || executable == "control-demo"
        || (executable == "xtask" && args.next() == Some("control-demo"))
}

fn scoped_pids(output: &str, root: &Path) -> Vec<u32> {
    let mut pid = None;
    let mut found = Vec::new();
    for line in output.lines() {
        if let Some(value) = line.strip_prefix('p') {
            pid = value.parse::<u32>().ok();
        } else if let Some(path) = line.strip_prefix('n')
            && Path::new(path).starts_with(root)
            && let Some(pid) = pid
        {
            found.push(pid);
        }
    }
    found
}

fn app_processes(deadline: Instant) -> Result<Vec<Process>> {
    let output = probe(
        Command::new("/bin/ps").args(["-axo", "pid=,stat=,etime=,command="]),
        deadline,
    )?
    .checked("ps")?;
    Ok(processes(&output)
        .into_iter()
        .filter(|process| app_process(&process.command))
        .collect())
}

/// `U` (uninterruptible wait) is routine during short disk reads and page
/// faults, and `E` alone only means exiting, so a process counts as stuck
/// only if the same process is still in `U` on a later sample.
fn kernel_stuck<'a>(first: &[Process], second: &'a [Process]) -> Vec<&'a Process> {
    second
        .iter()
        .filter(|later| {
            later.state.contains('U')
                && first.iter().any(|earlier| {
                    earlier.pid == later.pid
                        && earlier.command == later.command
                        && earlier.state.contains('U')
                })
        })
        .collect()
}

fn process_check(root: &Path, deadline: Instant) -> Result<String> {
    let first = app_processes(deadline)?;
    let (candidates, stuck) = if first.iter().any(|process| process.state.contains('U')) {
        thread::sleep(STUCK_CONFIRM_DELAY);
        let second = app_processes(deadline)?;
        let stuck: Vec<u32> = kernel_stuck(&first, &second)
            .iter()
            .map(|process| process.pid)
            .collect();
        (second, stuck)
    } else {
        (first, Vec::new())
    };
    let mut leftovers: Vec<String> = candidates
        .iter()
        .filter(|process| stuck.contains(&process.pid))
        .map(|process| {
            format!(
                "kernel-stuck (any checkout, U on two samples {} ms apart): {}",
                STUCK_CONFIRM_DELAY.as_millis(),
                process.line
            )
        })
        .collect();
    let mut scope_error = None;
    if !candidates.is_empty() {
        let pids = candidates
            .iter()
            .map(|p| p.pid.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let paths = probe(
            Command::new("/usr/sbin/lsof").args(["-nP", "-a", "-p", &pids, "-d", "cwd,txt", "-Fn"]),
            deadline,
        )?;
        // lsof returns 1 when all the candidates have exited.
        if paths.status.is_none()
            || paths
                .status
                .is_some_and(|status| !status.success() && status.code() != Some(1))
        {
            scope_error = Some(
                paths
                    .checked("lsof process scope")
                    .err()
                    .map_or_else(String::new, |error| error.to_string()),
            );
        } else {
            let scoped = scoped_pids(&paths.output, root);
            let inspected = scoped_pids(&paths.output, Path::new("/"));
            for process in candidates
                .iter()
                .filter(|process| !stuck.contains(&process.pid))
            {
                if scoped.contains(&process.pid) {
                    leftovers.push(format!("this checkout: {}", process.line));
                } else if !inspected.contains(&process.pid) {
                    // Signal zero checks existence without signalling the process.
                    let exists = unsafe { libc::kill(process.pid as i32, 0) } == 0
                        || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH);
                    if exists {
                        scope_error = Some(format!(
                            "could not inspect cwd/executable (permissions?) for {}; scope is unknown, not assumed healthy",
                            process.line
                        ));
                        break;
                    }
                }
            }
        }
    }
    if !leftovers.is_empty() || scope_error.is_some() {
        let mut message = String::new();
        if !leftovers.is_empty() {
            message = format!(
                "leftover app/demo processes (not killed):\n{}",
                leftovers.join("\n")
            );
        }
        if let Some(error) = scope_error {
            if !message.is_empty() {
                message.push('\n');
            }
            message.push_str(&error);
        }
        return Err(message.into());
    }
    Ok(format!(
        "no leftovers ({} app/demo processes in other checkouts ignored)",
        candidates.len()
    ))
}

fn volume_command() -> Command {
    let mut command = Command::new("/bin/sh");
    command.args([
        "-c",
        "for volume in /Volumes/*; do\n\
         [ \"$volume\" != '/Volumes/*' ] || break\n\
         printf 'stat %s\\n' \"$volume\"\n\
         /usr/bin/stat -L -f '%N: device %d' \"$volume\" || exit\n\
         done",
    ]);
    command
}

fn preflight(root: &Path) -> Result<i32> {
    preflight_checks(
        root,
        Command::new("/usr/sbin/diskutil").arg("list"),
        &mut volume_command(),
        &mut kernel_log("1h"),
    )
}

fn preflight_checks(
    root: &Path,
    disk_command: &mut Command,
    volume_command: &mut Command,
    log_command: &mut Command,
) -> Result<i32> {
    eprintln!(
        "verify-health: scope cwd/executable under {}; app/demo processes anywhere still in U after {} ms; existing processes are never killed",
        root.display(),
        STUCK_CONFIRM_DELAY.as_millis()
    );
    let start = Instant::now();
    let deadline = start + PROBE_BUDGET;
    let results = thread::scope(|scope| {
        let processes = scope.spawn(|| process_check(root, deadline));
        let disks = scope.spawn(|| probe(disk_command, deadline)?.checked("diskutil list"));
        let volumes = scope.spawn(|| probe(volume_command, deadline)?.checked("volume stat"));
        let kernel = scope.spawn(|| {
            let output = probe(log_command, deadline)?.checked("kernel log (no sudo)")?;
            let errors = io_errors(&output);
            if errors.is_empty() {
                Ok("no kernel I/O errors in the last hour".to_owned())
            } else {
                Err(format!(
                    "suspect disk/USB device (original kernel records):\n{}",
                    errors.join("\n")
                )
                .into())
            }
        });
        [
            ("processes", processes.join()),
            ("disks", disks.join()),
            ("volumes", volumes.join()),
            ("kernel", kernel.join()),
        ]
    });
    let mut failed = false;
    for (name, result) in results {
        match result.map_err(|_| format!("{name} probe panicked"))? {
            Ok(output) => eprintln!("{name}: {}", output.trim()),
            Err(error) => {
                failed = true;
                eprintln!("UNHEALTHY {name}: {error}");
            }
        }
    }
    eprintln!(
        "verify-health: preflight took {:.3} s",
        start.elapsed().as_secs_f64()
    );
    Ok(if failed { PREFLIGHT_FAILED } else { 0 })
}

fn diagnostics(start: Instant, group: u32) {
    eprintln!("verify-health: timeout diagnostics; owned process group {group}");
    let deadline = Instant::now() + DIAGNOSTIC_BUDGET;
    thread::scope(|scope| {
        scope.spawn(|| {
            let result = probe(
                Command::new("/bin/ps").args(["-axo", "pid,pgid,stat,etime,command"]),
                deadline,
            )
            .and_then(|p| p.checked("timeout ps"));
            match result {
                Ok(output) => {
                    for line in output.lines() {
                        let fields: Vec<_> = line.split_whitespace().collect();
                        let owned =
                            fields.get(1).and_then(|v| v.parse::<u32>().ok()) == Some(group);
                        if owned || (fields.len() > 4 && app_process(&fields[4..].join(" "))) {
                            eprintln!("{line}");
                        }
                    }
                }
                Err(error) => eprintln!("verify-health: {error}"),
            }
        });
        if cfg!(target_os = "macos") {
            scope.spawn(|| {
                let last = format!("{}s", start.elapsed().as_secs() + 1);
                match probe(&mut kernel_log(&last), deadline)
                    .and_then(|p| p.checked("timeout kernel log"))
                {
                    Ok(output) => eprintln!(
                        "kernel I/O errors since phase start:\n{}",
                        io_errors(&output).join("\n")
                    ),
                    Err(error) => eprintln!("verify-health: {error}"),
                }
            });
            scope.spawn(|| {
                match probe(Command::new("/usr/sbin/diskutil").arg("list"), deadline)
                    .and_then(|p| p.checked("timeout diskutil list"))
                {
                    Ok(output) => eprintln!("disk/device map:\n{output}"),
                    Err(error) => eprintln!("verify-health: {error}"),
                }
            });
        }
    });
}

fn watchdog(phase: &str, budget: Duration, command: &mut Command) -> Result<i32> {
    let start = Instant::now();
    eprintln!(
        "verify-health: START {phase} (budget {:.3} s)",
        budget.as_secs_f64()
    );
    let mut child = command.process_group(0).spawn()?;
    let status = match wait(&mut child, start + budget) {
        Ok(status) => status,
        Err(error) => {
            stop(child);
            return Err(error.into());
        }
    };
    if let Some(status) = status {
        eprintln!(
            "verify-health: END {phase}: {status} ({:.3} s)",
            start.elapsed().as_secs_f64()
        );
        return Ok(status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)));
    }
    eprintln!(
        "HUNG: {phase} (budget {:.3} s exceeded); last step START without END names the stuck demo step",
        budget.as_secs_f64()
    );
    diagnostics(start, child.id());
    stop(child);
    Ok(HUNG)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_ignores_other_worktrees_and_cargo_arguments() {
        assert!(app_process(
            "/repo/target/demo/photo-workflow-desktop --catalog x"
        ));
        assert!(app_process(
            "target/release/deps/photo_workflow_desktop-abc --test"
        ));
        assert!(app_process("target/debug/xtask control-demo"));
        assert!(!app_process("cargo clippy -p photo-workflow-desktop"));
        assert!(!app_process(
            "target/debug/xtask verify-health run demo -- control-demo"
        ));
        let output = "p12\nfcwd\nn/repo/work\nftxt\nn/repo/work/target/demo/app\np13\nfcwd\nn/repo/work-other\np14\nftxt\nn/repo/work/target/debug/app\n";
        assert_eq!(scoped_pids(output, Path::new("/repo/work")), [12, 12, 14]);
        let parsed = processes("12 UE 01:00 /repo/photo_workflow_desktop --test\n");
        assert_eq!(parsed[0].pid, 12);
        assert!(parsed[0].state.contains(['U', 'E']));
    }

    #[test]
    fn transient_u_and_exiting_processes_are_not_kernel_stuck() {
        let sample = |text: &str| processes(text);
        let first = sample(
            "10 U 00:01 /a/photo_workflow_desktop-x\n\
             11 E 00:01 /a/photo-workflow-desktop\n\
             12 U 00:05 /a/photo_workflow_desktop-y\n\
             13 UE 00:09 /a/photo-workflow-desktop\n\
             14 U 00:09 /a/photo_workflow_old\n",
        );
        let second = sample(
            "10 R 00:02 /a/photo_workflow_desktop-x\n\
             11 E 00:02 /a/photo-workflow-desktop\n\
             12 U 00:06 /a/photo_workflow_desktop-y\n\
             13 UE 00:10 /a/photo-workflow-desktop\n\
             14 U 00:00 /a/photo_workflow_reused_pid\n\
             15 U 00:00 /a/photo_workflow_new\n",
        );
        let stuck: Vec<u32> = kernel_stuck(&first, &second)
            .iter()
            .map(|process| process.pid)
            .collect();
        assert_eq!(stuck, [12, 13]);
    }

    #[test]
    fn reports_original_device_records_only() {
        let log = "header\nkernel: IOSCSIBlockCommandsDevice disk9: I/O error\nkernel: AppleUSBXHCI port 4 abort\nordinary record\n";
        assert_eq!(io_errors(log).len(), 2);
        assert!(io_errors(log)[0].contains("disk9"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn leftover_check_scopes_real_processes_by_cwd_without_killing_them() {
        let root = std::env::current_dir().unwrap().canonicalize().unwrap();
        let other = std::env::temp_dir().canonicalize().unwrap();
        for (cwd, leftover) in [(&root, true), (&other, false)] {
            let mut child = Command::new("/bin/sleep")
                .arg0("photo_workflow_health_test")
                .arg("60")
                .current_dir(cwd)
                .spawn()
                .unwrap();
            let result = process_check(&root, Instant::now() + PROBE_BUDGET);
            let still_running = child.try_wait().unwrap().is_none();
            child.kill().unwrap();
            child.wait().unwrap();
            assert!(still_running, "preflight must not kill existing processes");
            if leftover {
                let message = result.unwrap_err().to_string();
                assert!(message.contains("this checkout"), "{message}");
                assert!(message.contains("photo_workflow_health_test"), "{message}");
            } else {
                assert!(result.is_ok(), "{result:?}");
            }
        }
    }

    #[test]
    fn failing_preflight_probe_returns_immediately_with_its_message() {
        let start = Instant::now();
        let error = probe(
            Command::new("/bin/sh").args(["-c", "echo 'suspect disk99'; exit 7"]),
            start + PROBE_BUDGET,
        )
        .unwrap()
        .checked("diskutil list")
        .unwrap_err();
        assert!(error.to_string().contains("suspect disk99"));
        assert!(error.to_string().contains("diskutil list"));
        assert!(start.elapsed() < Duration::from_secs(2));
        assert_eq!(
            preflight_checks(
                Path::new("/nonexistent-health-test-checkout"),
                Command::new("/bin/sh").args(["-c", "echo 'suspect disk99'; exit 7"]),
                &mut Command::new("/usr/bin/true"),
                &mut Command::new("/usr/bin/true"),
            )
            .unwrap(),
            PREFLIGHT_FAILED
        );
        assert!(start.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn hung_probe_does_not_wait_for_pipe_holding_descendants() {
        let start = Instant::now();
        let error = probe(
            Command::new("/bin/sh").args(["-c", "echo 'stat /Volumes/suspect'; sleep 60 & wait"]),
            start + Duration::from_millis(100),
        )
        .unwrap()
        .checked("volume stat")
        .unwrap_err();
        assert!(error.to_string().contains("/Volumes/suspect"));
        assert!(error.to_string().contains("did not answer"));
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn watchdog_bounds_a_hang_and_preserves_a_normal_failure() {
        let start = Instant::now();
        assert_eq!(
            watchdog(
                "dummy-hang",
                Duration::from_millis(100),
                Command::new("/bin/sleep").arg("60")
            )
            .unwrap(),
            HUNG
        );
        assert!(start.elapsed() < Duration::from_secs(4));
        assert_eq!(
            watchdog(
                "failure",
                Duration::from_secs(2),
                Command::new("/bin/sh").args(["-c", "exit 7"])
            )
            .unwrap(),
            7
        );
    }
}
