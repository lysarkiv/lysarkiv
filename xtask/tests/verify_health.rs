use std::process::Command;
use std::time::{Duration, Instant};

#[test]
fn cli_reports_hung_phase_and_kills_its_descendants_only() {
    let mut unrelated = Command::new("/bin/sleep").arg("60").spawn().unwrap();
    let started = Instant::now();
    let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args([
            "verify-health",
            "run",
            "dummy-hang",
            "--seconds",
            "1",
            "--",
            "/bin/sh",
            "-c",
            "trap '' TERM; sleep 60 & echo descendant=$!; wait",
        ])
        .output()
        .unwrap();
    let unrelated_running = unrelated.try_wait().unwrap().is_none();
    unrelated.kill().unwrap();
    unrelated.wait().unwrap();
    assert!(unrelated_running, "another process must not be killed");
    assert_eq!(output.status.code(), Some(124));
    assert!(started.elapsed() < Duration::from_secs(5));
    let log = String::from_utf8(output.stderr).unwrap();
    assert!(log.contains("HUNG: dummy-hang"), "{log}");
    assert!(log.contains("owned process group"), "{log}");
    assert_descendant_stopped(output.stdout);
}

fn assert_descendant_stopped(output: Vec<u8>) {
    let stdout = String::from_utf8(output).unwrap();
    let pid: u32 = stdout
        .trim()
        .strip_prefix("descendant=")
        .unwrap()
        .parse()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let output = Command::new("/bin/ps")
            .args(["-p", &pid.to_string(), "-o", "stat="])
            .output()
            .unwrap();
        let state = String::from_utf8(output.stdout).unwrap();
        if state.trim().is_empty() || state.contains('Z') {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "descendant {pid} still running: {state}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn interrupting_wrapper_also_stops_its_phase() {
    let started = Instant::now();
    let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args([
            "verify-health",
            "run",
            "interrupt",
            "--seconds",
            "30",
            "--",
            "/bin/sh",
            "-c",
            "echo descendant=$$; kill -TERM \"$PPID\"; exec sleep 60",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(143));
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_descendant_stopped(output.stdout);
}

#[test]
fn cli_preserves_exit_status_and_rejects_invalid_budgets() {
    for (budget, expected) in [("2", 7), ("0", 125), ("bogus", 125)] {
        let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args([
                "verify-health",
                "run",
                "failure",
                "--seconds",
                budget,
                "--",
                "/bin/sh",
                "-c",
                "exit 7",
            ])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(expected));
    }
}
