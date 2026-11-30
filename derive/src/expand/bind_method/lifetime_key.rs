// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================

//! Stable keys for lifetimes collected from function signatures.

/// Identifies a named or position-based lifetime in a function signature.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) enum LifetimeKey {
    /// A lifetime declared with an explicit name.
    Named(
        /// The lifetime's identifier without its leading apostrophe.
        String,
    ),
    /// An elided lifetime identified by its source order.
    Elided(
        /// The zero-based order in which the elided lifetime appears.
        usize,
    ),
}
