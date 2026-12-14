// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================

//! Isolated-process checks for construction errors from a failed global context.

#![cfg(feature = "derive")]

use qubit_reflect::Reflect;
use qubit_reflect::TypeDescriptor;
use qubit_reflect::construct::ConstructionError;
use qubit_reflect::construct::ConstructionShape;
use qubit_reflect::construct::NamedFields;
use qubit_reflect::construct::UnitFields;
use qubit_reflect::construct::UpdateError;
use qubit_reflect::construct::UpdateInput;
use qubit_reflect::value::Local;

#[Reflect]
#[derive(Debug)]
struct ContextFailureStruct {
    value: u32,
}

#[Reflect]
#[derive(Debug)]
enum ContextFailureEnum {
    Unit,
}

qubit_reflect::__private::__inventory::submit! {
    qubit_reflect::__private::codegen_v4::registration::RegistrationFragment::for_reflected_type::<ContextFailureStruct>(
        "duplicate-context-failure-struct",
    )
}

#[test]
fn test_construction_and_update_return_the_cached_context_error() {
    let descriptor = TypeDescriptor::of::<ContextFailureStruct>();
    let context_error = match descriptor.try_construction() {
        Ok(_) => panic!("the duplicate linked type registration must fail context construction"),
        Err(error) => error,
    };

    let failure = descriptor
        .construct::<ContextFailureStruct, _>(NamedFields::<Local>::new().field("value", 7_u32))
        .expect_err("checked construction surfaces context initialization failure");
    assert!(
        matches!(failure.error(), ConstructionError::Context(error) if error == &context_error)
    );
    assert_eq!(failure.recovery().shape(), ConstructionShape::Named);

    let update = descriptor
        .update::<ContextFailureStruct, Local>(UpdateInput::new(ContextFailureStruct { value: 1 }));
    let failure = update.expect_err("checked update surfaces context initialization failure");
    assert!(matches!(failure.error(), UpdateError::Context(error) if error == &context_error));
    assert_eq!(
        failure
            .base()
            .downcast_ref::<ContextFailureStruct>()
            .map(|base| base.value),
        Some(1)
    );

    let variant = TypeDescriptor::of::<ContextFailureEnum>()
        .variant("Unit")
        .expect("variant metadata is static and remains available");
    let failure = variant
        .construct::<ContextFailureEnum, _>(UnitFields)
        .expect_err("variant construction surfaces context initialization failure");
    assert!(
        matches!(failure.error(), ConstructionError::Context(error) if error == &context_error)
    );
}
