// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================

use qubit_reflect::ReflectionContext;
use qubit_reflect::bind_method;
use qubit_reflect::descriptor::BorrowOrigin;
use qubit_reflect::descriptor::Reflect;
use qubit_reflect::descriptor::TypeRegistration;
use qubit_reflect::invoke::Invocation;
use qubit_reflect::invoke::InvocationOutput;
use qubit_reflect::register_method_binding;
use qubit_reflect::value::Local;
use qubit_reflect::value::ThreadSafe;

struct BorrowOriginTarget {
    text: String,
    value: usize,
}

impl Reflect for BorrowOriginTarget {
    fn __reflect_registration() -> &'static TypeRegistration<Self> {
        TypeRegistration::get_or_init_with(TypeRegistration::new)
    }
}

impl BorrowOriginTarget {
    fn receiver_text(&self) -> &str {
        self.text.as_str()
    }

    fn explicit_receiver_text(&self) -> &str {
        self.text.as_str()
    }

    fn parameter_text<'a>(&self, text: &'a str) -> &'a str {
        text
    }

    fn associated_parameter(text: &str) -> &str {
        text
    }

    fn either_text<'a>(&'a self, text: &'a str, use_receiver: bool) -> &'a str {
        if use_receiver { &self.text } else { text }
    }

    fn static_text() -> &'static str {
        "global"
    }

    fn explicit_static_parameter(text: (&'static str,)) -> &'static str {
        text.0
    }

    fn mutable_receiver(&mut self) -> &mut usize {
        &mut self.value
    }

    fn mutable_parameter<'a>(&self, value: &'a mut usize) -> &'a mut usize {
        value
    }
}

qubit_reflect::__private::codegen_v4::registration::submit_type!(BorrowOriginTarget);

register_method_binding!(
    BorrowOriginTarget::receiver_text as fn(&BorrowOriginTarget) -> &str,
    receiver = first
);
register_method_binding!(BorrowOriginTarget::parameter_text as for<'a> fn(&BorrowOriginTarget, &'a str) -> &'a str);
register_method_binding!(BorrowOriginTarget::associated_parameter as for<'a> fn(&'a str) -> &'a str);
register_method_binding!(BorrowOriginTarget::static_text as fn() -> &'static str);
register_method_binding!(BorrowOriginTarget::explicit_static_parameter as fn((&'static str,)) -> &'static str);
register_method_binding!(
    BorrowOriginTarget::mutable_parameter
        as thread_safe for<'a> fn(&BorrowOriginTarget, &'a mut usize) -> &'a mut usize
);

#[test]
fn test_explicit_and_linked_borrow_origins_cover_both_value_modes() {
    let receiver = bind_method!(
        BorrowOriginTarget::explicit_receiver_text
            as thread_safe for<'a> fn(&'a BorrowOriginTarget) -> &'a str,
        receiver = associated
    );
    let either =
        bind_method!(BorrowOriginTarget::either_text as for<'a> fn(&'a BorrowOriginTarget, &'a str, bool) -> &'a str);
    let mutable_receiver =
        bind_method!(BorrowOriginTarget::mutable_receiver as for<'a> fn(&'a mut BorrowOriginTarget) -> &'a mut usize);
    let context = ReflectionContext::builder()
        .include_linked()
        .bind(receiver)
        .bind(either)
        .bind(mutable_receiver)
        .build()
        .expect("linked and explicit borrow-origin bindings resolve");
    let target = BorrowOriginTarget {
        text: "receiver".to_owned(),
        value: 17,
    };

    let output = invoke(
        &context,
        "explicit_receiver_text",
        Invocation::<ThreadSafe>::on_ref(&target),
    );
    assert_shared_origins(output, &[BorrowOrigin::Receiver]);

    let output = invoke(&context, "receiver_text", Invocation::<Local>::on_ref(&target));
    assert_shared_origins(output, &[BorrowOrigin::Receiver]);

    let parameter = "argument";
    let output = invoke(
        &context,
        "parameter_text",
        Invocation::<Local>::on_ref(&target).arg_ref(parameter),
    );
    assert_shared_origins(output, &[BorrowOrigin::Parameter(0)]);

    let parameter = "associated argument";
    let output = invoke(
        &context,
        "associated_parameter",
        Invocation::<Local>::associated().arg_ref(parameter),
    );
    assert_shared_origins(output, &[BorrowOrigin::Parameter(0)]);

    let output = invoke(
        &context,
        "either_text",
        Invocation::<Local>::on_ref(&target).arg_ref("argument").arg(false),
    );
    assert_shared_origins(output, &[BorrowOrigin::Receiver, BorrowOrigin::Parameter(0)]);

    let output = invoke(&context, "static_text", Invocation::<Local>::associated());
    assert_shared_origins(output, &[BorrowOrigin::Static]);

    let output = invoke(
        &context,
        "explicit_static_parameter",
        Invocation::<Local>::associated().arg(("explicit static input",)),
    );
    assert_shared_origins(output, &[BorrowOrigin::Parameter(0), BorrowOrigin::Static]);

    let mut target = BorrowOriginTarget {
        text: "mutable".to_owned(),
        value: 23,
    };
    let output = invoke(&context, "mutable_receiver", Invocation::<Local>::on_mut(&mut target));
    assert_mutable_origin(output, BorrowOrigin::Receiver);

    let mut value = 29_usize;
    let output = invoke(
        &context,
        "mutable_parameter",
        Invocation::<ThreadSafe>::on_ref(&target).arg_mut(&mut value),
    );
    assert_mutable_origin(output, BorrowOrigin::Parameter(0));
}

fn invoke<'call, M: qubit_reflect::value::ValueMode>(
    context: &ReflectionContext,
    name: &str,
    invocation: Invocation<'call, M>,
) -> InvocationOutput<'call, M> {
    match context
        .type_of::<BorrowOriginTarget>()
        .method(name)
        .unwrap_or_else(|_| panic!("the bound method {name} is registered"))
        .invoke(invocation)
    {
        Ok(output) => output,
        Err(failure) => panic!(
            "the bound method {name} accepts these inputs: {:?}",
            failure.error().kind()
        ),
    }
}

fn assert_shared_origins<M: qubit_reflect::value::ValueMode>(
    output: InvocationOutput<'_, M>,
    expected: &[BorrowOrigin],
) {
    let InvocationOutput::Ref { origins, .. } = output else {
        panic!("the invocation returns a shared borrow");
    };
    assert_eq!(origins.as_ref(), expected);
}

fn assert_mutable_origin<M: qubit_reflect::value::ValueMode>(output: InvocationOutput<'_, M>, expected: BorrowOrigin) {
    let InvocationOutput::Mut { origin, .. } = output else {
        panic!("the invocation returns a mutable borrow");
    };
    assert_eq!(origin, expected);
}
