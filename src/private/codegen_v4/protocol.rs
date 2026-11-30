// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================

//! Compile-time handshake between generated code and its runtime.
//!
//! Derive output should reference this constant through
//! `qubit_reflect::__private::codegen_v4::protocol`. A macro can compare the
//! expected value in a const context so incompatible generated code fails at
//! compile time.

/// Version of the generated-code/runtime protocol.
pub const PROTOCOL_VERSION: u32 = 4;

/// Checks that generated code and the runtime use the same protocol version.
///
/// Generated code calls this function from a constant item so a mismatch is
/// reported while compiling the caller crate.
///
/// # Parameters
///
/// * `expected` — the protocol version embedded by generated code.
///
/// A consumer compiled against a different protocol version fails at compile
/// time:
///
/// ```compile_fail
/// use qubit_reflect::__private::codegen_v4::protocol::assert_protocol_version;
/// const _: () = assert_protocol_version(3);
/// ```
pub const fn assert_protocol_version(expected: u32) {
    assert!(
        expected == PROTOCOL_VERSION,
        "generated code and runtime protocol versions do not match",
    );
}

/// Marks runtimes that support generated bindings for input-independent
/// `'static` borrow results. Generated code calls this only when a binding
/// needs `BorrowOrigin::Static`, so earlier v4 runtimes remain compatible with
/// bindings that report only receiver or parameter origins.
pub const fn assert_static_borrow_origin_supported() {
    const {
        assert!(
            PROTOCOL_VERSION == 4,
            "static borrow origins require generated-code protocol v4",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::PROTOCOL_VERSION;
    use super::assert_protocol_version;
    use super::assert_static_borrow_origin_supported;

    #[test]
    fn test_accepts_the_current_protocol_version_at_runtime() {
        assert_protocol_version(PROTOCOL_VERSION);
    }

    #[test]
    fn test_reports_static_borrow_origin_support() {
        assert_static_borrow_origin_supported();
    }

    #[test]
    #[should_panic(expected = "generated code and runtime protocol versions do not match")]
    fn test_rejects_a_mismatched_protocol_version_at_runtime() {
        assert_protocol_version(PROTOCOL_VERSION - 1);
    }
}
