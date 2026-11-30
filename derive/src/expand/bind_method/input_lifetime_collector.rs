// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================

//! Visitor for collecting input lifetimes from a function signature.

use std::collections::HashSet;

use syn::Lifetime;
use syn::TypeFnPtr;
use syn::TypeReference;
use syn::visit_mut::VisitMut;

/// Collects explicit and elided lifetimes from signature inputs.
pub(super) struct InputLifetimeCollector {
    /// Names declared by explicit input lifetimes.
    pub(super) named: HashSet<String>,
    /// Source-order indices assigned to elided reference lifetimes.
    pub(super) elided: Vec<usize>,
    /// Index assigned to the next elided reference.
    pub(super) next_elided: usize,
}

impl VisitMut for InputLifetimeCollector {
    /// Records explicitly named lifetimes that can identify a borrowed result.
    ///
    /// # Parameters
    ///
    /// - `lifetime`: Lifetime visited in a function input type.
    fn visit_lifetime_mut(&mut self, lifetime: &mut Lifetime) {
        if lifetime.ident != "_" {
            self.named.insert(lifetime.ident.to_string());
        }
    }

    /// Records elided reference lifetimes in source order and visits their
    /// type.
    ///
    /// # Parameters
    ///
    /// - `reference`: Reference visited in a function input type.
    fn visit_type_reference_mut(&mut self, reference: &mut TypeReference) {
        if reference.lifetime.as_ref().is_none_or(|lifetime| lifetime.ident == "_") {
            self.elided.push(self.next_elided);
            self.next_elided += 1;
        }
        syn::visit_mut::visit_type_reference_mut(self, reference);
    }

    /// Treats a nested function pointer's lifetimes as a separate signature.
    ///
    /// # Parameters
    ///
    /// - `_`: Nested function pointer kept in its own lifetime scope.
    fn visit_type_fn_ptr_mut(&mut self, _: &mut TypeFnPtr) {}
}
