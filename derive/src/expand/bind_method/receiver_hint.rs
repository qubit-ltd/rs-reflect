// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================

//! Receiver selection hints for method binding macros.

/// Explicitly identifies which signature input acts as the receiver.
pub(super) enum ReceiverHint {
    /// The associated function's first parameter is the receiver.
    Associated,
    /// The first signature parameter is the receiver.
    First,
}
