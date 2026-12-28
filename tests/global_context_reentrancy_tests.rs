// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================

use std::fs;
use std::io;
use std::io::Read;
use std::io::Write;
use std::process::Child;
use std::process::Command;
use std::process::ExitStatus;
use std::process::Stdio;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use qubit_atomic::atomic::primitive::AtomicUsize;
use qubit_reflect::descriptor::Reflect;
use qubit_reflect::descriptor::TypeRegistration;

struct ReentrantFixture;

impl Reflect for ReentrantFixture {
    fn __reflect_registration() -> &'static TypeRegistration<Self> {
        if let Some(path) = std::env::var_os("QUBIT_REFLECT_REENTRANCY_MARKER") {
            let mut marker = fs::File::create(path).expect("create callback marker");
            marker.write_all(b"callback-entered").expect("write callback marker");
            let _ = qubit_reflect::ReflectionContext::global().types();
        }
        static REGISTRATION: TypeRegistration<ReentrantFixture> = TypeRegistration::new();
        &REGISTRATION
    }
}

qubit_reflect::__private::codegen_v4::registration::submit_type!(ReentrantFixture);

const CHILD_WATCHDOG_GRACE: Duration = Duration::from_secs(2);
const CHILD_STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
const CHILD_TIMEOUT: Duration = Duration::from_millis(100);
const CHILD_TIMEOUT_MARKER: &[u8] = b"child-timed-out-after-marker";
static NEXT_MARKER_ID: AtomicUsize = AtomicUsize::const_new(0);

#[test]
fn test_public_registration_callback_reentry_child() {
    let Some(mode) = std::env::var_os("QUBIT_REFLECT_REENTRANCY_CHILD") else {
        return;
    };
    let watchdog_millis = std::env::var("QUBIT_REFLECT_REENTRANCY_WATCHDOG_MS")
        .expect("child watchdog duration")
        .parse::<u64>()
        .expect("child watchdog duration is a u64");
    let watchdog = Duration::from_millis(watchdog_millis);
    match mode.to_str().expect("child mode is valid UTF-8") {
        "reentry" => {
            thread::spawn(move || {
                thread::sleep(watchdog);
                std::process::exit(124);
            });
            let panic = match std::panic::catch_unwind(|| qubit_reflect::ReflectionContext::global().types()) {
                Ok(_) => panic!("recursive global initialization must panic"),
                Err(panic) => panic,
            };
            assert!(
                panic
                    .downcast_ref::<String>()
                    .is_some_and(|message| { message == "recursive global reflection context initialization" })
                    || panic
                        .downcast_ref::<&str>()
                        .is_some_and(|message| { *message == "recursive global reflection context initialization" }),
                "unexpected panic payload: {panic:?}"
            );
        }
        "failure" => {
            let path = std::env::var_os("QUBIT_REFLECT_REENTRANCY_MARKER").expect("failure mode requires marker path");
            fs::write(path, b"child-failed-after-marker").expect("write failure marker");
            eprintln!("known child diagnostic before exit");
            std::process::exit(23);
        }
        "timeout" => {
            // Reproduce a child that takes longer than the timeout to become
            // ready.
            thread::sleep(CHILD_TIMEOUT * 2);
            let path = std::env::var_os("QUBIT_REFLECT_REENTRANCY_MARKER").expect("timeout mode requires marker path");
            let mut stdout = io::stdout().lock();
            writeln!(stdout, "timeout child stdout").expect("write timeout stdout");
            stdout.flush().expect("flush timeout stdout");
            let mut stderr = io::stderr().lock();
            writeln!(stderr, "timeout child stderr").expect("write timeout stderr");
            stderr.flush().expect("flush timeout stderr");
            fs::write(path, CHILD_TIMEOUT_MARKER).expect("write timeout marker");
            thread::sleep(watchdog);
            std::process::exit(124);
        }
        _ => panic!("unknown child mode"),
    }
}

struct ChildOutput {
    status: ExitStatus,
    timed_out: bool,
    process_error: Option<String>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    marker_contents: Option<Vec<u8>>,
    marker_removed: bool,
}

fn drain<R: Read + Send + 'static>(mut reader: R) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut output = Vec::new();
        reader.read_to_end(&mut output).expect("read child output");
        output
    })
}

fn wait_for_watchdog_and_reap(child: &mut std::process::Child) -> (ExitStatus, Option<String>) {
    match child.try_wait() {
        Ok(Some(status)) => (status, None),
        Ok(None) => (child.wait().expect("reap child at its bounded watchdog exit"), None),
        Err(error) => (
            child
                .wait()
                .expect("reap child at its bounded watchdog exit after try_wait error"),
            Some(error.to_string()),
        ),
    }
}

fn run_child(mode: &str, timeout: Duration) -> ChildOutput {
    run_child_with_kill(mode, timeout, Child::kill)
}

fn run_child_with_kill(
    mode: &str,
    timeout: Duration,
    mut kill_child: impl FnMut(&mut std::process::Child) -> io::Result<()>,
) -> ChildOutput {
    let marker = std::env::temp_dir().join(format!(
        "qubit-reflect-reentrancy-{}-{}-{}",
        std::process::id(),
        NEXT_MARKER_ID.relaxed().fetch_add(1),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock after epoch")
            .as_nanos()
    ));
    let mut child = Command::new(std::env::current_exe().expect("test executable path"))
        .arg("--exact")
        .arg("test_public_registration_callback_reentry_child")
        .arg("--nocapture")
        .env("QUBIT_REFLECT_REENTRANCY_CHILD", mode)
        .env(
            "QUBIT_REFLECT_REENTRANCY_WATCHDOG_MS",
            u64::try_from(timeout.as_millis().saturating_add(CHILD_WATCHDOG_GRACE.as_millis()))
                .unwrap_or(u64::MAX)
                .to_string(),
        )
        .env("QUBIT_REFLECT_REENTRANCY_MARKER", &marker)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start isolated child test");
    let stdout = drain(child.stdout.take().expect("child stdout pipe"));
    let stderr = drain(child.stderr.take().expect("child stderr pipe"));

    let mut awaiting_marker = mode == "timeout";
    let mut deadline = Instant::now()
        + if awaiting_marker {
            CHILD_STARTUP_TIMEOUT
        } else {
            timeout
        };
    let (status, timed_out, process_error) = loop {
        if let Some(status) = child.try_wait().expect("poll child") {
            break (status, false, None);
        }
        if awaiting_marker && fs::read(&marker).is_ok_and(|contents| contents == CHILD_TIMEOUT_MARKER) {
            awaiting_marker = false;
            deadline = Instant::now() + timeout;
        }
        if Instant::now() >= deadline {
            match child.try_wait().expect("check child before timeout kill") {
                Some(status) => break (status, true, None),
                None => {
                    let initial_kill_error = match kill_child(&mut child) {
                        Ok(()) => {
                            break (child.wait().expect("reap timed-out child"), true, None);
                        }
                        Err(error) => error,
                    };
                    let (status, recovery_error) = wait_for_watchdog_and_reap(&mut child);
                    break (
                        status,
                        true,
                        Some(format!(
                            "initial kill failed ({initial_kill_error}); child was reaped at its bounded watchdog exit (try_wait error: {recovery_error:?})"
                        )),
                    );
                }
            }
        }
        thread::sleep(Duration::from_millis(10));
    };

    let stdout = stdout.join().expect("join stdout reader");
    let stderr = stderr.join().expect("join stderr reader");
    let marker_contents = fs::read(&marker).ok();
    let marker_removed = fs::remove_file(&marker).is_ok();

    ChildOutput {
        status,
        timed_out,
        process_error,
        stdout,
        stderr,
        marker_contents,
        marker_removed,
    }
}

#[test]
fn test_public_registration_callback_reentry_is_bounded() {
    let output = run_child("reentry", Duration::from_secs(5));
    assert!(
        output.status.success()
            && !output.timed_out
            && output.process_error.is_none()
            && output.marker_contents.as_deref() == Some(b"callback-entered")
            && output.marker_removed
            && String::from_utf8_lossy(&output.stderr).contains("recursive global reflection context initialization"),
        "expected callback marker and reentry diagnostic before the deadline; status={:?}, timed_out={}, process_error={:?}, marker={:?}, stdout={}, stderr={}",
        output.status,
        output.timed_out,
        output.process_error,
        output.marker_contents,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_child_failure_collects_diagnostic_and_removes_marker() {
    let output = run_child("failure", Duration::from_secs(5));
    assert_eq!(output.status.code(), Some(23));
    assert!(!output.timed_out);
    assert!(output.process_error.is_none());
    assert_eq!(
        output.marker_contents.as_deref(),
        Some(b"child-failed-after-marker".as_slice())
    );
    assert!(output.marker_removed);
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("known child diagnostic before exit"),
        "expected child diagnostic in stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_child_timeout_is_killed_reaped_and_marker_removed() {
    let output = run_child("timeout", CHILD_TIMEOUT);
    assert!(
        output.process_error.is_none(),
        "child process management failed: {:?}",
        output.process_error
    );
    assert!(output.timed_out);
    assert!(!output.status.success());
    assert_eq!(output.marker_contents.as_deref(), Some(CHILD_TIMEOUT_MARKER));
    assert!(output.marker_removed);
}

#[test]
fn test_child_kill_failure_fallback_reaps_drains_and_cleans_before_reporting() {
    let mut inject_kill_failure = true;
    let output = run_child_with_kill("timeout", Duration::from_secs(1), |child| {
        if inject_kill_failure {
            inject_kill_failure = false;
            Err(io::Error::other("injected initial kill failure"))
        } else {
            child.kill()
        }
    });

    assert!(output.timed_out);
    assert_eq!(output.status.code(), Some(124));
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("timeout child stdout"),
        "expected drained stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("timeout child stderr"),
        "expected drained stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.marker_contents.as_deref(), Some(CHILD_TIMEOUT_MARKER));
    assert!(output.marker_removed);
    assert!(
        output
            .process_error
            .as_deref()
            .is_some_and(|error| { error.contains("injected initial kill failure") })
    );
}
