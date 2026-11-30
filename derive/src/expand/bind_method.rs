// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================

//! Call-site binding of one explicitly monomorphized method.

mod binding_input;
mod trait_binding_hint;

use proc_macro2::TokenStream;
use quote::ToTokens;
use quote::format_ident;
use quote::quote;
use std::collections::HashSet;
use syn::Expr;
use syn::ExprPath;
use syn::Lit;
use syn::Lifetime;
use syn::Result;
use syn::Type;
use syn::TypeFnPtr;
use syn::TypeReference;
use syn::parse2;
use syn::spanned::Spanned;
use syn::visit_mut::VisitMut;

use self::binding_input::BindingInput;
use self::binding_input::ReceiverHint;
use self::trait_binding_hint::TraitBindingHint;
use crate::expand::ExpansionContext;
use crate::expand::generic_environment::GenericEnvironment;

/// Expands `bind_method!(path as fn(signature))` to a concrete binding value.
///
/// # Parameters
///
/// - `input`: Binding macro tokens to parse and expand.
///
/// # Errors
///
/// Returns a syntax diagnostic when the runtime facade or binding is invalid.
pub(crate) fn expand(input: TokenStream) -> Result<TokenStream> {
    let context = ExpansionContext::from_attributes(&[])?;
    expand_with_context(input, &context)
}

/// Expands a binding using a pre-resolved runtime facade.
///
/// # Parameters
///
/// - `input`: Binding macro tokens to parse and expand.
/// - `context`: Resolved expansion context containing the runtime path.
///
/// # Errors
///
/// Returns a syntax diagnostic when the signature or trait binding is invalid.
pub(crate) fn expand_with_context(
    input: TokenStream,
    context: &ExpansionContext,
) -> Result<TokenStream> {
    let input: BindingInput = parse2(input)?;
    let asynchronous = input.asynchronous;
    let thread_safe = input.thread_safe;
    if input.signature.unsafety.is_some()
        || input.signature.abi.is_some()
        || input.signature.variadic.is_some()
    {
        return Err(syn::Error::new_spanned(
            input.signature,
            "bind_method! requires a safe, Rust ABI, non-variadic function signature",
        ));
    }
    if input.trait_binding.is_some() && input.method.qself.is_none() {
        return Err(syn::Error::new_spanned(
            &input.method,
            "trait identity hints require a fully qualified trait method path such as `<Target as Trait>::method`",
        ));
    }
    let facade = context.facade().clone();
    let method_path = input.method;
    let signature = input.signature;
    let method_ident = method_path
        .path
        .segments
        .last()
        .expect("method path is non-empty")
        .ident
        .clone();
    let specialization_arguments = match &method_path
        .path
        .segments
        .last()
        .expect("method path is non-empty")
        .arguments
    {
        syn::PathArguments::AngleBracketed(arguments) => arguments
            .args
            .iter()
            .map(|argument| specialization_argument(argument, &facade))
            .collect::<Result<Vec<_>>>()?,
        _ => Vec::new(),
    };
    let is_generic = !specialization_arguments.is_empty();
    let target_type = if let Some(qself) = &method_path.qself {
        (*qself.ty).clone()
    } else {
        let mut prefix = method_path.path.clone();
        prefix.segments.pop();
        if prefix.segments.trailing_punct() {
            prefix.segments.pop_punct();
        }
        if prefix.segments.is_empty() {
            return Err(syn::Error::new_spanned(
                method_path,
                "method path must include a concrete target type",
            ));
        }
        for segment in &mut prefix.segments {
            if let syn::PathArguments::AngleBracketed(arguments) = &mut segment.arguments {
                arguments.colon2_token = None;
            }
        }
        Type::Path(syn::TypePath {
            qself: None,
            path: prefix,
            attrs: Vec::new(),
        })
    };
    let inputs = &signature.inputs;
    let first_is_receiver = if matches!(
        input.receiver.as_ref(),
        Some(ReceiverHint::Associated | ReceiverHint::First)
    ) {
        !inputs.is_empty()
    } else {
        inputs.first().is_some_and(|arg| {
            receiver_target(&arg.ty).is_some_and(|candidate| {
                candidate.to_token_stream().to_string() == target_type.to_token_stream().to_string()
            })
        })
    };
    let mut input_types: Vec<Type> = inputs.iter().map(|arg| arg.ty.clone()).collect();
    let receiver_ty = if first_is_receiver {
        Some(input_types.remove(0))
    } else {
        None
    };
    let target = quote!(#target_type);
    let typed_method = if asynchronous {
        quote!(let __typed_method = #method_path;)
    } else {
        let function_type = quote!(#signature);
        quote!(let __typed_method: #function_type = #method_path;)
    };
    let receiver_kind = receiver_ty.as_ref().map(|receiver| {
        if is_pin_mut_type(receiver) {
            quote!(PinnedMutable)
        } else if is_pin_shared_type(receiver) {
            quote!(PinnedShared)
        } else if is_mut_reference(receiver) {
            quote!(Mutable)
        } else if is_reference(receiver) {
            quote!(Shared)
        } else {
            quote!(Owned)
        }
    });
    let receiver_metadata = receiver_kind.map_or_else(
        || quote!(::core::option::Option::None),
        |kind| {
            quote!(::core::option::Option::Some(#facade::__private::codegen_v4::invoke::ReceiverDescriptor::for_type::<#target>(
                #facade::__private::codegen_v4::invoke::ReceiverKind::#kind,
            )))
        },
    );
    let parameters: Vec<_> = input_types
        .iter()
        .enumerate()
        .map(|(index, ty)| {
            let ty_ir = crate::parse::convert_type(ty);
            let expression =
                super::traits::type_expression(&ty_ir, &GenericEnvironment::new(), &facade);
            let passing = if is_mut_reference(ty) {
                quote!(Mutable)
            } else if is_reference(ty) {
                quote!(Shared)
            } else {
                quote!(Owned)
            };
            let concrete_type = if let Type::Reference(reference) = ty {
                &reference.elem
            } else {
                ty
            };
            quote!(#facade::__private::codegen_v4::invoke::ParameterMetadata::new(
                #index,
                #facade::__private::codegen_v4::invoke::ParameterPattern::Identifier(""),
                #facade::__private::codegen_v4::invoke::PassingMode::#passing,
                #expression,
            ).with_concrete_type::<#concrete_type>())
        })
        .collect();
    let (return_metadata, return_kind) = if asynchronous {
        let output_ty = match &signature.output {
            syn::ReturnType::Default => syn::parse_quote!(()),
            syn::ReturnType::Type(_, ty) => (**ty).clone(),
        };
        let ty_ir = crate::parse::convert_type(&output_ty);
        let expression =
            super::traits::type_expression(&ty_ir, &GenericEnvironment::new(), &facade);
        (
            quote!(#facade::__private::codegen_v4::invoke::ReturnMetadata::new(
                #facade::__private::codegen_v4::invoke::ReturnKind::Future,
                #expression,
            )),
            "Future",
        )
    } else {
        match &signature.output {
            syn::ReturnType::Default => (
                quote!(#facade::__private::codegen_v4::invoke::ReturnMetadata::unit()),
                "Unit",
            ),
            syn::ReturnType::Type(_, ty) if matches!(**ty, Type::Tuple(ref tuple) if tuple.elems.is_empty()) => {
                (
                    quote!(#facade::__private::codegen_v4::invoke::ReturnMetadata::unit()),
                    "Unit",
                )
            }
            syn::ReturnType::Type(_, ty) => {
                let ty_ir = crate::parse::convert_type(ty);
                let expression =
                    super::traits::type_expression(&ty_ir, &GenericEnvironment::new(), &facade);
                let (kind, kind_name) = if is_mut_reference(ty) {
                    (quote!(Mutable), "Mutable")
                } else if is_reference(ty) {
                    (quote!(Shared), "Shared")
                } else if matches!(**ty, Type::Never(_)) {
                    (quote!(Never), "Never")
                } else {
                    (quote!(Owned), "Owned")
                };
                let metadata = quote!(#facade::__private::codegen_v4::invoke::ReturnMetadata::new(
                    #facade::__private::codegen_v4::invoke::ReturnKind::#kind,
                    #expression,
                ));
                let metadata = if !asynchronous
                    && !is_mut_reference(ty)
                    && !is_reference(ty)
                    && !matches!(**ty, Type::Never(_))
                    && !matches!(**ty, Type::ImplTrait(_) | Type::Infer(_))
                    && !is_str_type(ty)
                {
                    quote!(#metadata.with_concrete_type::<#ty>())
                } else {
                    metadata
                };
                (metadata, kind_name)
            }
        }
    };
    let return_borrow_origins = if !asynchronous {
        match &signature.output {
            syn::ReturnType::Type(_, output) if is_reference(output) => {
                Some(borrow_origins(&signature, first_is_receiver, output)?)
            }
            _ => None,
        }
    } else {
        None
    };
    let generic_definition = quote!(#facade::__private::codegen_v4::expression::GenericDefinitionMetadata::new(&[], &[]));
    let method_name = syn::LitStr::new(&method_ident.to_string(), method_ident.span());
    let implementation = syn::LitStr::new(
        &target_type.to_token_stream().to_string(),
        method_path.span(),
    );
    let namespace = if let Some(qself) = &method_path.qself {
        let mut trait_path = syn::Path {
            leading_colon: method_path.path.leading_colon,
            segments: method_path
                .path
                .segments
                .iter()
                .take(qself.position)
                .cloned()
                .collect(),
        };
        let trait_name = syn::LitStr::new(&source_trait_path(&trait_path), trait_path.span());
        let identity_arguments =
            trait_path
                .segments
                .last()
                .and_then(|segment| match &segment.arguments {
                    syn::PathArguments::AngleBracketed(arguments) => Some(&arguments.args),
                    _ => None,
                });
        let mut identity = Vec::new();
        for argument in identity_arguments.into_iter().flatten() {
            if let Some(argument_identity) = trait_argument_identity(argument, &facade)? {
                identity.push(argument_identity);
            }
        }
        let identity_len = identity.len();
        let (definition, identity_setup) = match input.trait_binding.as_ref() {
            Some(TraitBindingHint::Reflected(canonical_path)) => {
                let definition_provider = trait_definition_provider_path(canonical_path);
                let source_path = trait_path.clone();
                (
                    quote!(::core::option::Option::Some(#definition_provider().metadata())),
                    quote! {
                        let (_, __qubit_trait_identity, _, _) =
                            <#target as #source_path>::__qbr_trait_application_metadata();
                        let __qubit_trait_identity =
                            ::std::boxed::Box::leak(__qubit_trait_identity);
                    },
                )
            }
            Some(TraitBindingHint::External(handle)) => (
                quote!(::core::option::Option::Some(#handle::__qubit_reflect_trait_definition().metadata())),
                quote! {
                    let __qubit_trait_identity = ::std::boxed::Box::leak(
                        ::std::vec![#(#identity),*].into_boxed_slice(),
                    );
                },
            ),
            None => {
                let definition_provider = trait_definition_provider_path(&trait_path);
                (
                    quote!(::core::option::Option::Some(#definition_provider().metadata())),
                    quote! {
                        static __QUBIT_BIND_METHOD_TRAIT_APPLICATION_IDENTITY:
                            [#facade::__private::codegen_v4::traits::ArgumentIdentity; #identity_len] =
                            [#(#identity),*];
                        let __qubit_trait_identity =
                            &__QUBIT_BIND_METHOD_TRAIT_APPLICATION_IDENTITY[..];
                    },
                )
            }
        };
        let namespace_trait = match input.trait_binding.as_ref() {
            Some(TraitBindingHint::External(handle)) => {
                quote!(#handle::__qubit_reflect_trait_definition().path())
            }
            _ => quote!(#trait_name),
        };
        for segment in &mut trait_path.segments {
            segment.arguments = syn::PathArguments::None;
        }
        quote!({
            #identity_setup
            #facade::__private::codegen_v4::invoke::MethodNamespaceMetadata::TraitApplication {
            trait_: #namespace_trait,
            implementation: #implementation,
            identity: __qubit_trait_identity,
            definition: #definition,
        }})
    } else {
        quote!(#facade::__private::codegen_v4::invoke::MethodNamespaceMetadata::Inherent {
            implementation: #implementation,
        })
    };
    let qualifiers = quote!(#facade::__private::codegen_v4::invoke::MethodQualifiers::new(false, #asynchronous, false, false));
    let metadata = quote! {
        fn __qubit_bind_method_metadata() -> &'static #facade::__private::codegen_v4::invoke::MethodMetadata {
            static VALUE: ::std::sync::OnceLock<#facade::__private::codegen_v4::invoke::MethodMetadata> = ::std::sync::OnceLock::new();
            VALUE.get_or_init(|| {
                static GENERICS: #facade::__private::codegen_v4::expression::GenericDefinitionMetadata = #generic_definition;
                let parameters = ::std::boxed::Box::leak(
                    ::std::vec![#(#parameters),*].into_boxed_slice(),
                );
                let output = ::std::boxed::Box::leak(::std::boxed::Box::new(#return_metadata));
                #facade::__private::codegen_v4::invoke::MethodMetadata::from_spec(
                    #facade::__private::codegen_v4::invoke::MethodMetadataSpec::new(
                        #method_name,
                        #namespace,
                        #facade::__private::codegen_v4::invoke::MethodVisibility::Public,
                        #receiver_metadata,
                        parameters,
                        output,
                        #qualifiers,
                        &GENERICS,
                        #is_generic,
                        false,
                    ),
                )
            })
        }
    };
    let argument_names: Vec<_> = (0..input_types.len())
        .map(|index| format_ident!("__arg_{index}"))
        .collect();
    let argument_bindings: Vec<_> = input_types
        .iter()
        .enumerate()
        .map(|(index, ty)| binding(ty, index, &facade))
        .collect();
    let receiver_binding = receiver_ty.as_ref().map_or_else(
        || quote!(let (_receiver, __arguments) = __validated.into_parts();),
        |receiver| {
            if is_pin_mut_type(receiver) {
                quote! {
                    let (_receiver, __arguments) = __validated.into_parts();
                    let __receiver = __pinned_receiver.downcast_mut::<#target>()
                        .unwrap_or_else(|| ::core::unreachable!("validated invocation checked pinned receiver"));
                }
            } else if is_pin_shared_type(receiver) {
                quote! {
                    let (_receiver, __arguments) = __validated.into_parts();
                    let __receiver = __pinned_receiver.downcast_ref::<#target>()
                        .unwrap_or_else(|| ::core::unreachable!("validated invocation checked pinned receiver"));
                }
            } else if is_mut_reference(receiver) {
                quote! {
                    let (__receiver, __arguments) = __validated.into_parts();
                    let __receiver = __receiver.expect("validated invocation has a receiver")
                        .into_mut::<#target>()
                        .unwrap_or_else(|_| ::core::unreachable!("validated invocation checked receiver"));
                }
            } else if is_reference(receiver) {
                quote! {
                    let (__receiver, __arguments) = __validated.into_parts();
                    let __receiver = __receiver.expect("validated invocation has a receiver");
                    let __receiver = match __receiver.into_ref::<#target>() {
                        ::core::result::Result::Ok(value) => value,
                        ::core::result::Result::Err(receiver) => receiver.into_mut::<#target>()
                            .map(|value| &*value)
                            .unwrap_or_else(|_| ::core::unreachable!("validated invocation checked receiver")),
                    };
                }
            } else {
                quote! {
                    let (__receiver, __arguments) = __validated.into_parts();
                    let __receiver = __receiver.expect("validated invocation has a receiver")
                        .into_owned::<#target>()
                        .unwrap_or_else(|_| ::core::unreachable!("validated invocation checked receiver"));
                }
            }
        },
    );
    let call_arguments: Vec<_> = receiver_ty
        .as_ref()
        .map(|_| quote!(__receiver))
        .into_iter()
        .chain(argument_names.iter().map(|name| quote!(#name)))
        .collect();
    let call = quote!(let __call = __typed_method(#(#call_arguments),*););
    let output = match return_kind {
        "Unit" => {
            quote!({ __call; #facade::__private::codegen_v4::invoke::InvocationOutput::unit() })
        }
        "Shared" => {
            let origins = return_borrow_origins
                .as_ref()
                .expect("shared return has inferred borrow origins")
                .iter()
                .map(|origin| borrow_origin_tokens(origin, &facade));
            quote!(#facade::__private::codegen_v4::invoke::InvocationOutput::shared_with_origins(
                __call,
                &[#(#origins),*],
            ))
        }
        "Mutable" => {
            let origin = return_borrow_origins
                .as_ref()
                .expect("mutable return has inferred borrow origin")
                .first()
                .expect("mutable return origin is unique");
            let origin = borrow_origin_tokens(origin, &facade);
            quote!(#facade::__private::codegen_v4::invoke::InvocationOutput::mutable(
                __call,
                #origin,
            ))
        }
        "Future" => {
            let output_ty = match &signature.output {
                syn::ReturnType::Default => syn::parse_quote!(()),
                syn::ReturnType::Type(_, ty) => (**ty).clone(),
            };
            if matches!(output_ty, Type::Tuple(ref tuple) if tuple.elems.is_empty()) {
                quote!(#facade::__private::codegen_v4::invoke::InvocationOutput::future(async move {
                    let _: () = __call.await;
                    #facade::__private::codegen_v4::invoke::InvocationOutput::unit()
                }))
            } else if let Type::ImplTrait(opaque) = &output_ty {
                let output_bounds = opaque
                    .bounds
                    .iter()
                    .filter(|bound| {
                        matches!(
                            bound,
                            syn::TypeParamBound::Trait(_) | syn::TypeParamBound::Lifetime(_)
                        )
                    })
                    .collect::<Vec<_>>();
                let output_type_check = if output_bounds.is_empty() {
                    quote!(let __result = __call.await;)
                } else {
                    quote! {
                        fn __qubit_reflect_assert_output<__QubitOutput: #(#output_bounds)+*>(
                            value: __QubitOutput,
                        ) -> __QubitOutput {
                            value
                        }
                        let __result = __qubit_reflect_assert_output(__call.await);
                    }
                };
                quote!(#facade::__private::codegen_v4::invoke::InvocationOutput::future(async move {
                    #output_type_check
                    #facade::__private::codegen_v4::invoke::InvocationOutput::owned(__result)
                }))
            } else if matches!(output_ty, Type::Never(_)) {
                quote!(#facade::__private::codegen_v4::invoke::InvocationOutput::future(async move {
                    match __call.await {}
                }))
            } else {
                quote!(#facade::__private::codegen_v4::invoke::InvocationOutput::future(async move {
                    let __result: #output_ty = __call.await;
                    #facade::__private::codegen_v4::invoke::InvocationOutput::owned(__result)
                }))
            }
        }
        "Never" => quote!(match __call {}),
        _ => quote!(#facade::__private::codegen_v4::invoke::InvocationOutput::owned(__call)),
    };
    let mode = if thread_safe {
        quote!(#facade::__private::codegen_v4::value::ThreadSafe)
    } else {
        quote!(#facade::__private::codegen_v4::value::Local)
    };
    let adapter_fn = format_ident!("__qubit_bind_method_adapter");
    let pinned = receiver_ty
        .as_ref()
        .is_some_and(|ty| is_pin_mut_type(ty) || is_pin_shared_type(ty));
    let adapter = if pinned {
        let constructor = if receiver_ty.as_ref().is_some_and(is_pin_mut_type) {
            quote!(mutable)
        } else {
            quote!(shared)
        };
        quote! {
            static __QUBIT_BIND_METHOD_ADAPTER: #facade::__private::codegen_v4::invoke::PinnedFunctionInvocationAdapter<#mode, #target> =
                #facade::__private::codegen_v4::invoke::PinnedFunctionInvocationAdapter::<#mode, #target>::#constructor(#adapter_fn);
        }
    } else {
        quote! {
            static __QUBIT_BIND_METHOD_ADAPTER: #facade::__private::codegen_v4::invoke::FunctionInvocationAdapter<#mode> =
                #facade::__private::codegen_v4::invoke::FunctionInvocationAdapter::<#mode>::new(#adapter_fn);
        }
    };
    let adapter_args = if pinned {
        quote!(
            __pinned_receiver: #facade::__private::codegen_v4::invoke::PinnedReceiver<'call>,
            __validated: #facade::__private::codegen_v4::invoke::ValidatedInvocation<'call, #mode>,
        )
    } else {
        quote!(__validated: #facade::__private::codegen_v4::invoke::ValidatedInvocation<'call, #mode>)
    };
    let adapters = if pinned {
        if thread_safe {
            quote!(#facade::__private::codegen_v4::invoke::InvocationAdapters::builder().pinned_thread_safe::<#target>(&__QUBIT_BIND_METHOD_ADAPTER).build())
        } else {
            quote!(#facade::__private::codegen_v4::invoke::InvocationAdapters::builder().pinned_local::<#target>(&__QUBIT_BIND_METHOD_ADAPTER).build())
        }
    } else if thread_safe && asynchronous {
        quote!(#facade::__private::codegen_v4::invoke::InvocationAdapters::builder().thread_safe(&__QUBIT_BIND_METHOD_ADAPTER).build())
    } else if thread_safe {
        quote!(#facade::__private::codegen_v4::invoke::InvocationAdapters::builder().thread_safe(&__QUBIT_BIND_METHOD_ADAPTER).catching_thread_safe(&__QUBIT_BIND_METHOD_ADAPTER).build())
    } else if asynchronous {
        quote!(#facade::__private::codegen_v4::invoke::InvocationAdapters::builder().local(&__QUBIT_BIND_METHOD_ADAPTER).build())
    } else {
        quote!(#facade::__private::codegen_v4::invoke::InvocationAdapters::builder().local(&__QUBIT_BIND_METHOD_ADAPTER).catching_local(&__QUBIT_BIND_METHOD_ADAPTER).build())
    };
    let static_borrow_origin_guard = return_borrow_origins
        .as_ref()
        .is_some_and(|origins| origins.contains(&BindingBorrowOrigin::Static))
        .then(|| quote!(const _: () = #facade::__private::codegen_v4::protocol::assert_static_borrow_origin_supported();));
    let binding = if is_generic {
        let specialization_argument_count = specialization_arguments.len();
        quote! {
            static __QUBIT_BIND_METHOD_SPECIALIZATION_ARGUMENTS:
                [#facade::__private::codegen_v4::invoke::MethodSpecializationArgument; #specialization_argument_count] =
                [#(#specialization_arguments),*];
            static __QUBIT_BIND_METHOD_SPECIALIZATIONS:
                [#facade::__private::codegen_v4::invoke::MethodSpecializationSpec; 1] = [
                #facade::__private::codegen_v4::invoke::MethodSpecializationSpec::new(
                    &__QUBIT_BIND_METHOD_SPECIALIZATION_ARGUMENTS,
                    #adapters,
                ),
            ];
            #facade::__private::codegen_v4::registration::bind_method::<#target>(
                __qubit_bind_method_metadata(),
                #adapters,
            )
            .with_specializations(&__QUBIT_BIND_METHOD_SPECIALIZATIONS)
        }
    } else {
        quote!(#facade::__private::codegen_v4::registration::bind_method::<#target>(__qubit_bind_method_metadata(), #adapters))
    };
    let shim = quote! {
        #static_borrow_origin_guard
        #metadata
        fn #adapter_fn<'call>(#adapter_args) -> #facade::__private::codegen_v4::invoke::InvocationOutput<'call, #mode> {
            #typed_method
            #receiver_binding
            let mut arguments = __arguments.into_vec().into_iter();
            #(#argument_bindings)*
            #call
            #output
        }
        #adapter
    };
    Ok(quote! {{
        const _: () = #facade::__private::codegen_v4::protocol::assert_protocol_version(4);
        #shim
        #binding
    }})
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum LifetimeKey {
    Named(String),
    Elided(usize),
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum BindingBorrowOrigin {
    Receiver,
    Parameter(usize),
    Static,
}

struct InputLifetimeCollector {
    named: HashSet<String>,
    elided: Vec<usize>,
    next_elided: usize,
}

impl VisitMut for InputLifetimeCollector {
    fn visit_lifetime_mut(&mut self, lifetime: &mut Lifetime) {
        if lifetime.ident != "_" {
            self.named.insert(lifetime.ident.to_string());
        }
    }

    fn visit_type_reference_mut(&mut self, reference: &mut TypeReference) {
        if reference
            .lifetime
            .as_ref()
            .is_none_or(|lifetime| lifetime.ident == "_")
        {
            self.elided.push(self.next_elided);
            self.next_elided += 1;
        }
        syn::visit_mut::visit_type_reference_mut(self, reference);
    }

    fn visit_type_fn_ptr_mut(&mut self, _: &mut TypeFnPtr) {}
}

/// Infers which function inputs can support a returned reference lifetime.
///
/// # Parameters
///
/// - `signature`: Function-pointer type used to validate the bound method.
/// - `receiver`: Whether input zero is the reflected receiver.
/// - `output`: Reference type returned by the method.
///
/// # Errors
///
/// Returns a diagnostic when an elided output lifetime is ambiguous or a
/// mutable output lifetime maps to more than one invocation input.
fn borrow_origins(
    signature: &TypeFnPtr,
    receiver: bool,
    output: &Type,
) -> Result<Vec<BindingBorrowOrigin>> {
    let Type::Reference(output_reference) = output else {
        return Ok(Vec::new());
    };
    let output_is_static = output_reference
        .lifetime
        .as_ref()
        .is_some_and(|lifetime| lifetime.ident == "static");

    let mut next_elided = 0;
    let mut input_sources = Vec::new();
    let mut input_lifetimes = HashSet::new();
    for (index, input) in signature.inputs.iter().enumerate() {
        let mut ty = input.ty.clone();
        let mut collector = InputLifetimeCollector {
            named: HashSet::new(),
            elided: Vec::new(),
            next_elided,
        };
        collector.visit_type_mut(&mut ty);
        next_elided = collector.next_elided;
        let mut lifetimes = collector
            .named
            .into_iter()
            .map(LifetimeKey::Named)
            .collect::<HashSet<_>>();
        lifetimes.extend(collector.elided.into_iter().map(LifetimeKey::Elided));
        input_lifetimes.extend(lifetimes.iter().cloned());
        let origin = if receiver && index == 0 {
            BindingBorrowOrigin::Receiver
        } else {
            BindingBorrowOrigin::Parameter(index - usize::from(receiver))
        };
        input_sources.push((origin, lifetimes));
    }

    let output_lifetime = if let Some(lifetime) = output_reference
        .lifetime
        .as_ref()
        .filter(|lifetime| lifetime.ident != "_")
    {
        Some(LifetimeKey::Named(lifetime.ident.to_string()))
    } else {
        match input_lifetimes.len() {
            0 => None,
            1 => input_lifetimes.into_iter().next(),
            _ => {
                return Err(syn::Error::new_spanned(
                    output,
                    "cannot infer the source of an elided return lifetime; specify its input lifetime",
                ));
            }
        }
    };

    let Some(output_lifetime) = output_lifetime else {
        return Ok(vec![BindingBorrowOrigin::Static]);
    };
    let mut origins = Vec::new();
    for (origin, lifetimes) in input_sources {
        if lifetimes.contains(&output_lifetime) && !origins.contains(&origin) {
            origins.push(origin);
        }
    }
    if output_is_static || origins.is_empty() {
        origins.push(BindingBorrowOrigin::Static);
    }
    if is_mut_reference(output) && origins.len() != 1 {
        return Err(syn::Error::new_spanned(
            output,
            "cannot infer a unique borrow origin for this mutable return; its lifetime matches multiple inputs",
        ));
    }
    Ok(origins)
}

/// Converts an inferred borrow origin to its generated runtime path.
fn borrow_origin_tokens(origin: &BindingBorrowOrigin, facade: &TokenStream) -> TokenStream {
    match origin {
        BindingBorrowOrigin::Receiver => {
            quote!(#facade::__private::codegen_v4::invoke::BorrowOrigin::Receiver)
        }
        BindingBorrowOrigin::Parameter(index) => {
            quote!(#facade::__private::codegen_v4::invoke::BorrowOrigin::Parameter(#index))
        }
        BindingBorrowOrigin::Static => {
            quote!(#facade::__private::codegen_v4::invoke::BorrowOrigin::Static)
        }
    }
}

/// Formats a source trait path using its original path segments.
///
/// # Parameters
///
/// - `path`: Trait path from the binding hint.
fn source_trait_path(path: &syn::Path) -> String {
    let mut source = path
        .segments
        .iter()
        .map(|segment| segment.ident.to_string())
        .collect::<Vec<_>>()
        .join("::");
    if path.leading_colon.is_some() {
        source.insert_str(0, "::");
    }
    source
}

/// Rewrites a local trait path to the generated definition provider.
///
/// # Parameters
///
/// - `path`: Reflected trait path attached to a qualified method.
fn trait_definition_provider_path(path: &syn::Path) -> syn::Path {
    let mut provider: syn::Path = path.clone();
    let last = provider
        .segments
        .last_mut()
        .expect("a qualified method trait path has a final segment");
    last.ident = format_ident!("__QubitReflectTraitDef_{}_SPEC", last.ident);
    last.arguments = syn::PathArguments::None;
    provider
}

/// Emits identity metadata for a supported type or const trait argument.
///
/// Lifetime arguments are omitted because they do not distinguish runtime
/// trait implementations.
///
/// # Parameters
///
/// - `argument`: Source generic argument to encode.
/// - `facade`: Runtime facade path used by generated metadata.
///
/// # Errors
///
/// Returns an error when a const argument cannot be converted.
fn trait_argument_identity(
    argument: &syn::GenericArgument,
    facade: &TokenStream,
) -> Result<Option<TokenStream>> {
    let identity = quote!(#facade::__private::codegen_v4::traits::ArgumentIdentity);
    let token = match argument {
        syn::GenericArgument::Type(ty) => quote!(#identity::type_argument::<#ty>()),
        // Runtime trait application identity intentionally omits lifetimes,
        // which do not distinguish Rust trait implementations at runtime.
        syn::GenericArgument::Lifetime(_) => return Ok(None),
        syn::GenericArgument::Const(expression) => {
            let expression = expression.to_token_stream();
            let value = super::expression_codegen::const_expression(
                &expression,
                &GenericEnvironment::new(),
                facade,
            );
            quote!(#identity::const_argument(
                #value.expect("supported const trait arguments are available")
            ))
        }
        syn::GenericArgument::AssocType(_)
        | syn::GenericArgument::AssocConst(_)
        | syn::GenericArgument::Constraint(_) => return Ok(None),
        _ => {
            return Err(syn::Error::new_spanned(
                argument,
                "trait application identity supports only type, lifetime, and const arguments",
            ));
        }
    };
    Ok(Some(token))
}

/// Expands a concrete method binding into a linked method-catalog registration.
///
/// # Parameters
///
/// - `input`: Method binding tokens to register in the catalog.
///
/// # Errors
///
/// Returns a syntax diagnostic when the runtime path or binding is invalid.
pub(crate) fn expand_registered(input: TokenStream) -> Result<TokenStream> {
    let context = ExpansionContext::from_attributes(&[])?;
    expand_registered_with_context(input, &context)
}

/// Expands a linked registration using a pre-resolved runtime facade.
///
/// # Parameters
///
/// - `input`: Method binding tokens to register in the catalog.
/// - `context`: Resolved expansion context containing the runtime path.
///
/// # Errors
///
/// Returns a syntax diagnostic when the method path cannot be registered.
pub(crate) fn expand_registered_with_context(
    input: TokenStream,
    context: &ExpansionContext,
) -> Result<TokenStream> {
    let binding_input: BindingInput = parse2(input.clone())?;
    let target_type = binding_target_type(&binding_input.method)?;
    let binding = expand_with_context(input.clone(), context)?;
    let provider = registered_provider_ident(&input, binding_input.method.span());
    let facade = context.facade().clone();
    let codegen = quote!(#facade::__private::codegen_v4);
    Ok(quote! {
        const _: () = #facade::__private::codegen_v4::protocol::assert_protocol_version(4);

        fn #provider() -> &'static [#codegen::invoke::EffectiveMethod] {
            static VALUE: ::std::sync::OnceLock<
                ::std::boxed::Box<[#codegen::invoke::EffectiveMethod]>,
            > = ::std::sync::OnceLock::new();
            VALUE.get_or_init(|| {
                let binding = #binding;
                ::std::vec![binding.effective()].into_boxed_slice()
            })
        }
        #codegen::invoke::submit_method_catalog_provider!(#target_type, #provider);
    })
}

/// Extracts the target type from a concrete or qualified method path.
///
/// # Parameters
///
/// - `method_path`: Method expression path whose receiver type is inferred.
///
/// # Errors
///
/// Returns an error when the path does not identify a concrete target type.
fn binding_target_type(method_path: &ExprPath) -> Result<Type> {
    if let Some(qself) = &method_path.qself {
        return Ok((*qself.ty).clone());
    }
    let mut prefix = method_path.path.clone();
    prefix.segments.pop();
    if prefix.segments.trailing_punct() {
        prefix.segments.pop_punct();
    }
    if prefix.segments.is_empty() {
        return Err(syn::Error::new_spanned(
            method_path,
            "method path must include a concrete target type",
        ));
    }
    for segment in &mut prefix.segments {
        if let syn::PathArguments::AngleBracketed(arguments) = &mut segment.arguments {
            arguments.colon2_token = None;
        }
    }
    Ok(Type::Path(syn::TypePath {
        qself: None,
        path: prefix,
        attrs: Vec::new(),
    }))
}

/// Derives a stable generated identifier from input tokens and source location.
///
/// # Parameters
///
/// - `input`: Macro input used as part of the stable identifier seed.
/// - `span`: Source location distinguishing otherwise equal invocations.
fn registered_provider_ident(input: &TokenStream, span: proc_macro2::Span) -> proc_macro2::Ident {
    let start = span.start();
    let source = format!("{input}:{}:{}", start.line, start.column);
    let hash = source.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    format_ident!("__qubit_reflect_registered_method_catalog_{hash:016x}")
}

/// Encodes one supported method specialization argument for the runtime.
///
/// # Parameters
///
/// - `argument`: Type, lifetime, or scalar const argument from the source path.
/// - `facade`: Runtime facade path used by generated argument metadata.
///
/// # Errors
///
/// Returns a diagnostic for unsupported argument kinds or const expressions.
fn specialization_argument(
    argument: &syn::GenericArgument,
    facade: &TokenStream,
) -> Result<TokenStream> {
    let path = quote!(#facade::__private::codegen_v4::invoke::MethodSpecializationArgument);
    let token = match argument {
        syn::GenericArgument::Type(ty) => quote!(#path::type_argument::<#ty>()),
        syn::GenericArgument::Lifetime(lifetime) => {
            let lifetime =
                syn::LitStr::new(&lifetime.to_token_stream().to_string(), lifetime.span());
            quote!(#path::lifetime(#lifetime))
        }
        syn::GenericArgument::Const(expression) => {
            const_specialization_argument(expression, &path)?
        }
        other => {
            return Err(syn::Error::new_spanned(
                other,
                "method specialization accepts only type, lifetime, and scalar const arguments",
            ));
        }
    };
    Ok(token)
}

/// Encodes a scalar literal const argument for method specialization.
///
/// # Parameters
///
/// - `expression`: Source const expression to validate and encode.
/// - `path`: Runtime specialization-argument path.
///
/// # Errors
///
/// Returns a diagnostic unless the expression is a supported scalar literal.
fn const_specialization_argument(expression: &Expr, path: &TokenStream) -> Result<TokenStream> {
    let (negative, literal) = match expression {
        Expr::Lit(literal) => (false, &literal.lit),
        Expr::Unary(unary) if matches!(unary.op, syn::UnOp::Neg(_)) => {
            let Expr::Lit(literal) = unary.expr.as_ref() else {
                return Err(syn::Error::new_spanned(
                    expression,
                    "method specialization const argument must be a scalar literal",
                ));
            };
            (true, &literal.lit)
        }
        _ => {
            return Err(syn::Error::new_spanned(
                expression,
                "method specialization const argument must be a typed scalar literal",
            ));
        }
    };
    let token = match literal {
        Lit::Bool(value) => {
            if negative {
                return Err(syn::Error::new_spanned(
                    expression,
                    "boolean const cannot be negative",
                ));
            }
            let value = value.value;
            quote!(#path::const_bool(#value))
        }
        Lit::Char(value) => {
            if negative {
                return Err(syn::Error::new_spanned(
                    expression,
                    "character const cannot be negative",
                ));
            }
            let value = value.value();
            quote!(#path::const_char(#value))
        }
        Lit::Int(value) => {
            let suffix = value.suffix();
            let raw_digits = value.base10_digits();
            let (negative, magnitude_digits) = raw_digits
                .strip_prefix('-')
                .map_or((negative, raw_digits), |digits| (true, digits));
            if suffix.is_empty() {
                let magnitude = magnitude_digits.parse::<u128>().map_err(|error| {
                    syn::Error::new_spanned(
                        expression,
                        format!(
                            "integer const specialization `{raw_digits}` is out of range: {error}"
                        ),
                    )
                })?;
                quote!(#path::const_integer_literal(#negative, #magnitude))
            } else {
                let constructor = match suffix {
                    "i8" => quote!(i8),
                    "i16" => quote!(i16),
                    "i32" => quote!(i32),
                    "i64" => quote!(i64),
                    "i128" => quote!(i128),
                    "isize" => quote!(isize),
                    "u8" if !negative => quote!(u8),
                    "u16" if !negative => quote!(u16),
                    "u32" if !negative => quote!(u32),
                    "u64" if !negative => quote!(u64),
                    "u128" if !negative => quote!(u128),
                    "usize" if !negative => quote!(usize),
                    _ => {
                        return Err(syn::Error::new_spanned(
                            expression,
                            "unsupported integer const specialization type",
                        ));
                    }
                };
                quote!(#path::#constructor(#expression))
            }
        }
        _ => {
            return Err(syn::Error::new_spanned(
                expression,
                "method specialization const argument must be a bool, char, or typed integer literal",
            ));
        }
    };
    Ok(token)
}

/// Returns the pointee type used as the invocation receiver target.
///
/// # Parameters
///
/// - `ty`: Receiver type, optionally wrapped in a reference or `Pin`.
fn receiver_target(ty: &Type) -> Option<&Type> {
    match ty {
        Type::Reference(reference) => Some(&reference.elem),
        Type::Path(path)
            if path
                .path
                .segments
                .last()
                .is_some_and(|segment| segment.ident == "Pin") =>
        {
            let syn::PathArguments::AngleBracketed(arguments) =
                &path.path.segments.last()?.arguments
            else {
                return None;
            };
            match arguments.args.first()? {
                syn::GenericArgument::Type(Type::Reference(reference)) => Some(&reference.elem),
                _ => None,
            }
        }
        other => Some(other),
    }
}

/// Reports whether a type is `Pin<&mut T>` for some pointee `T`.
///
/// # Parameters
///
/// - `ty`: Receiver type to inspect.
fn is_pin_mut_type(ty: &Type) -> bool {
    matches!(ty, Type::Path(path)
    if path.path.segments.last().is_some_and(|segment| segment.ident == "Pin")
        && path.path.segments.last().is_some_and(|segment| matches!(&segment.arguments,
            syn::PathArguments::AngleBracketed(arguments)
                if matches!(arguments.args.first(), Some(syn::GenericArgument::Type(Type::Reference(reference))) if reference.mutability.is_some())
        )))
}

/// Reports whether a type is `Pin<&T>` for some pointee `T`.
///
/// # Parameters
///
/// - `ty`: Receiver type to inspect.
fn is_pin_shared_type(ty: &Type) -> bool {
    matches!(ty, Type::Path(path)
    if path.path.segments.last().is_some_and(|segment| segment.ident == "Pin")
        && path.path.segments.last().is_some_and(|segment| matches!(&segment.arguments,
            syn::PathArguments::AngleBracketed(arguments)
                if matches!(arguments.args.first(), Some(syn::GenericArgument::Type(Type::Reference(reference))) if reference.mutability.is_none())
        )))
}

/// Reports whether a type is a mutable reference.
///
/// # Parameters
///
/// - `ty`: Type syntax to inspect.
fn is_mut_reference(ty: &Type) -> bool {
    matches!(ty, Type::Reference(reference) if reference.mutability.is_some())
}

/// Reports whether a type is a reference of either mutability.
///
/// # Parameters
///
/// - `ty`: Type syntax to inspect.
fn is_reference(ty: &Type) -> bool {
    matches!(ty, Type::Reference(_))
}

/// Reports whether a type path names the unsized string type `str`.
///
/// # Parameters
///
/// - `ty`: Type syntax to inspect.
fn is_str_type(ty: &Type) -> bool {
    matches!(ty, Type::Path(path) if path.path.is_ident("str"))
}

/// Generates extraction code for one argument in a dynamic invocation.
///
/// # Parameters
///
/// - `ty`: Declared argument type used for the downcast.
/// - `index`: Position used to name the generated local binding.
/// - `_facade`: Runtime facade retained for the helper's call contract.
fn binding(ty: &Type, index: usize, _facade: &TokenStream) -> TokenStream {
    let value = format_ident!("__arg_{index}");
    match ty {
        Type::Reference(reference) if reference.mutability.is_some() => {
            let element = &reference.elem;
            quote! {
                let #value: &mut #element = arguments.next()
                    .expect("validated invocation contains each declared argument")
                    .into_mut::<#element>()
                    .unwrap_or_else(|_| ::core::unreachable!("validated invocation checked argument type and mode"));
            }
        }
        Type::Reference(reference) => {
            let element = &reference.elem;
            quote! {
                let #value = arguments.next()
                    .expect("validated invocation contains each declared argument");
                let #value: &#element = match #value.into_ref::<#element>() {
                    ::core::result::Result::Ok(value) => value,
                    ::core::result::Result::Err(value) => match value.into_mut::<#element>() {
                        ::core::result::Result::Ok(value) => &*value,
                        ::core::result::Result::Err(_) => ::core::unreachable!("validated invocation checked argument type and mode"),
                    },
                };
            }
        }
        _ => quote! {
            let #value: #ty = arguments.next()
                .expect("validated invocation contains each declared argument")
                .into_owned::<#ty>()
                .unwrap_or_else(|_| ::core::unreachable!("validated invocation checked argument type and mode"));
        },
    }
}

#[cfg(test)]
mod borrow_origin_tests {
    use super::BindingBorrowOrigin;
    use super::borrow_origins;
    use syn::ReturnType;
    use syn::TypeFnPtr;

    #[test]
    fn explicit_static_output_includes_matching_input_and_static_origins() {
        let signature: TypeFnPtr = syn::parse_quote!(fn((&'static str,)) -> &'static str);
        let ReturnType::Type(_, output) = &signature.output else {
            panic!("the function pointer has an explicit output type");
        };

        let origins = borrow_origins(&signature, false, output)
            .expect("the explicit static output has representable borrow origins");

        assert_eq!(
            origins,
            [BindingBorrowOrigin::Parameter(0), BindingBorrowOrigin::Static],
        );
    }
}
