// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================

//! Compile-time contracts for public reflection macros.

#![cfg(feature = "derive")]

use std::path::PathBuf;
use std::sync::Mutex;

static TRYBUILD_LOCK: Mutex<()> = Mutex::new(());

fn configure_cargo_target_dir_adapter() {
    let adapter =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scripts/cargo-target-dir-adapter.sh");
    let target_dir = std::env::var_os("CARGO_TARGET_DIR");
    // SAFETY: each trybuild test holds TRYBUILD_LOCK, and this integration-test
    // binary has no other tests that access the process environment.
    unsafe {
        std::env::set_var("CARGO", adapter);
        if let Some(target_dir) = target_dir {
            std::env::set_var("RS_REFLECT_CARGO_TARGET_DIR", target_dir);
        } else {
            std::env::remove_var("RS_REFLECT_CARGO_TARGET_DIR");
        }
    }
}

#[test]
fn test_reflection_macro_ui_contracts() {
    let _lock = TRYBUILD_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    configure_cargo_target_dir_adapter();
    let cases = trybuild::TestCases::new();
    cases.pass("tests/ui/pass/*.rs");
    cases.compile_fail("tests/ui/fail/*.rs");
}

#[test]
fn test_capability_handles_cannot_escape_their_context_lifetime() {
    let _lock = TRYBUILD_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    configure_cargo_target_dir_adapter();
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/ui/fail/capability_context_escape.rs");
}

#[test]
fn test_removed_v3_public_names_stay_unavailable() {
    let _lock = TRYBUILD_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    configure_cargo_target_dir_adapter();
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/ui/fail/removed_v3_facade_names.rs");
    cases.compile_fail("tests/ui/fail/removed_public_id_error.rs");
}
