// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================

use qubit_atomic::atomic::primitive::AtomicUsize;

use crate::runtime::context::ReflectionContext;
use crate::runtime::descriptor::Reflect;
use crate::runtime::descriptor::TypeDescriptor;
use crate::runtime::descriptor::TypeRegistration;

static REGISTRATION_CALLS: AtomicUsize = AtomicUsize::const_new(0);

struct Fixture;

impl Reflect for Fixture {
    fn __reflect_registration() -> &'static TypeRegistration<Self> {
        REGISTRATION_CALLS.seq_cst().fetch_add(1);
        static REGISTRATION: TypeRegistration<Fixture> = TypeRegistration::new();
        &REGISTRATION
    }
}

#[test]
fn test_descriptor_is_bound_to_the_requested_context() {
    let context = ReflectionContext::empty();
    let descriptor = TypeDescriptor::new(Fixture::__reflect_registration().metadata(), &context);

    assert!(std::ptr::eq(descriptor.context(), &context));
    assert_eq!(descriptor.type_id(), std::any::TypeId::of::<Fixture>());
}

#[test]
fn test_of_uses_the_global_context_without_building_aggregate_state() {
    REGISTRATION_CALLS.store_seq_cst(0);
    let before = ReflectionContext::global() as *const ReflectionContext;
    let descriptor = TypeDescriptor::of::<Fixture>();

    assert_eq!(descriptor.type_id(), std::any::TypeId::of::<Fixture>());
    assert!(std::ptr::eq(descriptor.context(), ReflectionContext::global()));
    assert_eq!(before, ReflectionContext::global() as *const ReflectionContext);
    assert_eq!(REGISTRATION_CALLS.load_seq_cst(), 1);
}
