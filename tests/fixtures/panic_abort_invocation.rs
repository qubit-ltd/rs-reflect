// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Compile fixture for invocation behavior in `panic = "abort"` builds.

use std::sync::Arc;

use qubit_atomic::atomic::primitive::AtomicUsize;
#[cfg(panic = "abort")]
use qubit_reflect::Invocation;
use qubit_reflect::Reflect;
use qubit_reflect::ReflectImpl;
#[cfg(panic = "abort")]
use qubit_reflect::invoke::CaughtInvocationFailure;
#[cfg(panic = "abort")]
use qubit_reflect::invoke::InvocationErrorKind;
#[cfg(panic = "abort")]
use qubit_reflect::value::Local;

#[Reflect]
struct AbortPayload {
    value: String,
    #[reflect(skip)]
    drops: Arc<AtomicUsize>,
}

impl Drop for AbortPayload {
    fn drop(&mut self) {
        self.drops.seq_cst().fetch_add(1);
    }
}

#[Reflect]
struct Worker {
    value: usize,
    #[reflect(skip)]
    calls: Arc<AtomicUsize>,
}

#[ReflectImpl]
impl Worker {
    pub fn set(&mut self, value: AbortPayload) {
        self.calls.seq_cst().fetch_add(1);
        self.value = value.value.len();
    }
}

#[cfg(not(panic = "abort"))]
fn main() {
    panic!("panic_abort_invocation_fixture must be run with panic=abort");
}

#[cfg(panic = "abort")]
fn main() {
    println!("panic strategy: abort");
    let calls = Arc::new(AtomicUsize::new(0));
    let mut worker = Worker {
        value: 0,
        calls: Arc::clone(&calls),
    };
    let drops = Arc::new(AtomicUsize::new(0));
    let payload = AbortPayload {
        value: String::from("recovered value"),
        drops: Arc::clone(&drops),
    };
    let method = qubit_reflect::ReflectionContext::global()
        .type_of::<Worker>()
        .method("set")
        .expect("the panic method must be registered");
    let rejected =
        match method.invoke_catching(Invocation::<Local>::on_mut(&mut worker).arg(payload)) {
            Err(CaughtInvocationFailure::Rejected(rejected)) => rejected,
            Err(CaughtInvocationFailure::Panicked(_)) => {
                panic!("abort mode must reject before entering the user method");
            }
            Ok(_) => panic!("panic=abort cannot support catching dispatch"),
        };
    assert!(matches!(
        rejected.error().kind(),
        InvocationErrorKind::ValueModeUnavailable
    ));
    assert_eq!(calls.load_seq_cst(), 0);
    assert_eq!(drops.load_seq_cst(), 0);
    println!(
        "after catching rejection: calls={}, payload drops={}",
        calls.load_seq_cst(),
        drops.load_seq_cst()
    );
    let recovered = rejected.into_invocation();
    assert_eq!(calls.load_seq_cst(), 0);
    assert_eq!(drops.load_seq_cst(), 0);
    let output = match method.invoke(recovered) {
        Ok(output) => output,
        Err(_) => panic!("normal invocation should reuse the recovered input"),
    };
    assert!(matches!(output, qubit_reflect::InvocationOutput::Unit));
    drop(output);
    assert_eq!(worker.value, "recovered value".len());
    assert_eq!(calls.load_seq_cst(), 1);
    assert_eq!(drops.load_seq_cst(), 1);
    println!(
        "after ordinary recovery invocation: calls={}, payload drops={}",
        calls.load_seq_cst(),
        drops.load_seq_cst()
    );
}
