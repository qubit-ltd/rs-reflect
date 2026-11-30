// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================

use qubit_reflect::bind_method;

struct Target;

impl Target {
    fn call(_: &Self) {}
}

fn main() {
    let _ = bind_method!(Target::call as fn(&Target), receiver = first, receiver = associated);
}
