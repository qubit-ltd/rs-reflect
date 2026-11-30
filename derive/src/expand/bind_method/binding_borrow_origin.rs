// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================

//! Borrow sources represented in generated binding metadata.

/// Describes one input that can support a borrowed method result.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum BindingBorrowOrigin {
    /// The method receiver supports the returned reference.
    Receiver,
    /// The numbered function argument supports the returned reference.
    Parameter(
        /// Zero-based argument index after excluding the receiver, if present.
        usize,
    ),
    /// The returned reference is independent of all invocation inputs.
    Static,
}
