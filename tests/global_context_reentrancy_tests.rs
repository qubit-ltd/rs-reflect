// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================

use std::fs;
use std::io::Read;
use std::io::Write;
use std::process::Command;
use std::process::ExitStatus;
use std::process::Stdio;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use qubit_reflect::descriptor::Reflect;
use qubit_reflect::descriptor::TypeRegistration;

struct ReentrantFixture;

impl Reflect for ReentrantFixture {
    fn __reflect_registration() -> &'static TypeRegistration<Self> {
        if let Some(path) = std::env::var_os("QUBIT_REFLECT_REENTRANCY_MARKER") {
            let mut marker = fs::File::create(path).expect("create callback marker");
            marker
                .write_all(b"callback-entered")
                .expect("write callback marker");
            let _ = qubit_reflect::ReflectionContext::global().types();
        }
        static REGISTRATION: TypeRegistration<ReentrantFixture> = TypeRegistration::new();
        &REGISTRATION
    }
}

qubit_reflect::__private::codegen_v4::registration::submit_type!(ReentrantFixture);

#[test]
fn test_public_registration_callback_reentry_child() {
    let Some(mode) = std::env::var_os("QUBIT_REFLECT_REENTRANCY_CHILD") else {
        return;
    };
    match mode.to_str().expect("child mode is valid UTF-8") {
        "reentry" => {
            let panic = match std::panic::catch_unwind(|| {
                qubit_reflect::ReflectionContext::global().types()
            }) {
                Ok(_) => panic!("recursive global initialization must panic"),
                Err(panic) => panic,
            };
            assert!(
                panic.downcast_ref::<String>().is_some_and(|message| {
                    message == "recursive global reflection context initialization"
                }) || panic.downcast_ref::<&str>().is_some_and(|message| {
                    *message == "recursive global reflection context initialization"
                }),
                "unexpected panic payload: {panic:?}"
            );
        }
        "failure" => {
            let path = std::env::var_os("QUBIT_REFLECT_REENTRANCY_MARKER")
                .expect("failure mode requires marker path");
            fs::write(path, b"child-failed-after-marker").expect("write failure marker");
            eprintln!("known child diagnostic before exit");
            std::process::exit(23);
        }
        "timeout" => {
            let path = std::env::var_os("QUBIT_REFLECT_REENTRANCY_MARKER")
                .expect("timeout mode requires marker path");
            fs::write(path, b"child-timed-out-after-marker").expect("write timeout marker");
            loop {
                thread::sleep(Duration::from_secs(1));
            }
        }
        _ => panic!("unknown child mode"),
    }
}

struct ChildOutput {
    status: Option<ExitStatus>,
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

fn run_child(mode: &str, timeout: Duration) -> ChildOutput {
    let marker = std::env::temp_dir().join(format!(
        "qubit-reflect-reentrancy-{}-{}",
        std::process::id(),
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
        .env("QUBIT_REFLECT_REENTRANCY_MARKER", &marker)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start isolated child test");
    let stdout = drain(child.stdout.take().expect("child stdout pipe"));
    let stderr = drain(child.stderr.take().expect("child stderr pipe"));

    let deadline = Instant::now() + timeout;
    let (status, timed_out, process_error) = loop {
        if let Some(status) = child.try_wait().expect("poll child") {
            break (Some(status), false, None);
        }
        if Instant::now() >= deadline {
            match child.try_wait().expect("check child before timeout kill") {
                Some(status) => break (Some(status), true, None),
                None => match child.kill() {
                    Ok(()) => {
                        break (
                            Some(child.wait().expect("reap timed-out child")),
                            true,
                            None,
                        );
                    }
                    Err(kill_error) => match child.try_wait() {
                        Ok(Some(status)) => break (Some(status), true, None),
                        Ok(None) => {
                            break (
                                None,
                                true,
                                Some(format!(
                                    "failed to kill timed-out child, which is still running: {kill_error}"
                                )),
                            );
                        }
                        Err(wait_error) => {
                            break (
                                None,
                                true,
                                Some(format!(
                                    "failed to kill timed-out child ({kill_error}) and could not confirm its exit ({wait_error})"
                                )),
                            );
                        }
                    },
                },
            }
        }
        thread::sleep(Duration::from_millis(10));
    };

    let (stdout, stderr) = if status.is_some() {
        (
            stdout.join().expect("join stdout reader"),
            stderr.join().expect("join stderr reader"),
        )
    } else {
        // The child may still be alive after an unexpected kill failure. Drop
        // the handles instead of waiting indefinitely for pipe closure.
        drop(stdout);
        drop(stderr);
        (Vec::new(), Vec::new())
    };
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
        output
            .status
            .as_ref()
            .is_some_and(|status| status.success())
            && !output.timed_out
            && output.process_error.is_none()
            && output.marker_contents.as_deref() == Some(b"callback-entered")
            && output.marker_removed
            && String::from_utf8_lossy(&output.stderr)
                .contains("recursive global reflection context initialization"),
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
    assert_eq!(output.status.as_ref().and_then(ExitStatus::code), Some(23));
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
    let output = run_child("timeout", Duration::from_millis(100));
    assert!(
        output.process_error.is_none(),
        "child process management failed: {:?}",
        output.process_error
    );
    assert!(output.timed_out);
    assert!(
        output
            .status
            .as_ref()
            .is_some_and(|status| !status.success())
    );
    assert_eq!(
        output.marker_contents.as_deref(),
        Some(b"child-timed-out-after-marker".as_slice())
    );
    assert!(output.marker_removed);
}
