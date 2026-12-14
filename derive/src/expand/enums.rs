// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================

//! Expansion of non-generic reflected enum declarations.

use proc_macro2::TokenStream;
use quote::format_ident;
use quote::quote;
use syn::DeriveInput;
use syn::Ident;
use syn::Lifetime;
use syn::LitInt;
use syn::Meta;
use syn::Token;
use syn::parse_quote;
use syn::parse2;
use syn::punctuated::Punctuated;

use super::enum_repr_ir::EnumReprIr;
use crate::expand::ExpansionContext;
use crate::ir::GenericKindIr;
use crate::ir::HelperName;
use crate::ir::TypeDeclarationIr;
use crate::ir::TypeDeclarationKindIr;
use crate::ir::VariantIr;
use crate::ir::VariantKindIr;

/// Expands an enum root, its variants, and safe active-variant field adapters.
///
/// # Parameters
///
/// - `declaration`: Validated enum declaration and reflection attributes.
/// - `context`: Expansion context containing the caller-visible runtime path.
///
/// # Returns
///
/// Returns generated enum reflection, access, construction, and registration
/// items, or a diagnostic if retained generic syntax is malformed.
///
/// # Errors
///
/// Returns a syntax diagnostic when the declaration is not an enum or retained
/// generic syntax cannot be parsed.
pub(crate) fn expand(declaration: TypeDeclarationIr, context: &ExpansionContext) -> syn::Result<TokenStream> {
    expand_v4(declaration, context)
}

/// Generates reflection metadata and accessors for an enum declaration.
///
/// The function retains the source enum's conditional fields and variant
/// availability when emitting its v4 providers.
///
/// # Parameters
///
/// - `declaration`: Parsed enum declaration whose fields and variants are
///   emitted.
/// - `context`: Expansion context providing the runtime facade and fingerprint.
fn expand_v4(declaration: TypeDeclarationIr, context: &ExpansionContext) -> syn::Result<TokenStream> {
    if declaration.kind != TypeDeclarationKindIr::Enum {
        return Err(syn::Error::new(
            declaration.span,
            "cannot expand Reflect for non-enum declaration",
        ));
    }
    let facade = context.facade().clone();
    let name = declaration.name.clone();
    let owner_name = name.to_string();
    let fingerprint = context.fingerprint(&declaration.retained_tokens.to_string());
    let module = format_ident!("__qubit_reflect_v4_enum_{fingerprint:016x}");
    let marker = format_ident!("TypeDefinitionMarker");
    let environment = super::generic_environment::GenericEnvironment::from_generics(&declaration.generics);
    let constructible_variants: Vec<_> = declaration
        .variants
        .iter()
        .filter(|variant| {
            !variant
                .attributes
                .iter()
                .any(|attribute| attribute.name == HelperName::Skip)
                && super::generics::variant_cfg_attributes(&declaration, variant.index).is_empty()
                && !has_skipped_source_field(&declaration, variant.index)
                && variant.fields.iter().all(|field| {
                    field
                        .attributes
                        .iter()
                        .any(|attribute| attribute.name == HelperName::Skip)
                        || super::structs::supports_construction(&field.ty, &owner_name)
                })
                && variant.fields.iter().all(|field| {
                    super::generics::field_cfg_attributes(&declaration, Some(variant.index), field.index).is_empty()
                })
                && variant.fields.iter().all(|field| {
                    !field
                        .attributes
                        .iter()
                        .any(|attribute| attribute.name == HelperName::Skip)
                })
        })
        .map(|variant| variant.index)
        .collect();
    let thread_safe_construction = !declaration.local_only
        && declaration.generics.params.is_empty()
        && declaration.variants.iter().all(|variant| {
            !variant
                .attributes
                .iter()
                .any(|attribute| attribute.name == HelperName::Skip)
                && super::generics::variant_cfg_attributes(&declaration, variant.index).is_empty()
                && !has_skipped_source_field(&declaration, variant.index)
                && variant.fields.iter().all(|field| {
                    !field
                        .attributes
                        .iter()
                        .any(|attribute| attribute.name == HelperName::Skip)
                        && super::structs::supports_construction(&field.ty, &owner_name)
                        && super::generics::field_cfg_attributes(&declaration, Some(variant.index), field.index)
                            .is_empty()
                })
        });
    let integer_repr = declaration
        .variants
        .iter()
        .all(|variant| variant.kind == VariantKindIr::Unit)
        .then(|| {
            declaration.generics.params.is_empty().then(|| {
                enum_representations(&declaration.retained_tokens)
                    .iter()
                    .find_map(EnumReprIr::integer_name)
            })
        })
        .flatten()
        .flatten();
    let mut generics = super::generics::parse_type_generics(&declaration)?;
    {
        let where_clause = generics.make_where_clause();
        for parameter in declaration
            .generics
            .params
            .iter()
            .filter(|parameter| parameter.kind == GenericKindIr::Lifetime)
        {
            let lifetime = Lifetime::new(&format!("'{}", parameter.name), parameter.span);
            where_clause.predicates.push(parse_quote!(#lifetime: 'static));
        }
        for parameter in declaration
            .generics
            .params
            .iter()
            .filter(|parameter| parameter.kind == GenericKindIr::Type)
        {
            let parameter = crate::internal::source_ident(&parameter.name, parameter.span);
            where_clause.predicates.push(parse_quote!(#parameter: 'static));
        }
        for variant in &declaration.variants {
            if !super::generics::variant_cfg_attributes(&declaration, variant.index).is_empty() {
                continue;
            }
            for field in &variant.fields {
                if field
                    .attributes
                    .iter()
                    .any(|attribute| attribute.name == HelperName::Skip)
                    || !super::structs::supports_reflection(&field.ty, &owner_name)
                    || !super::generics::field_cfg_attributes(&declaration, Some(variant.index), field.index).is_empty()
                {
                    continue;
                }
                let ty = &field.ty.tokens;
                where_clause
                    .predicates
                    .push(parse_quote!(#ty: #facade::__private::codegen_v4::descriptor::Reflect));
            }
        }
    }
    let (impl_generics, type_generics, where_clause) = generics.split_for_impl();
    let mut methods = Vec::new();
    let mut variant_metadata = Vec::new();
    let mut construction_plans = Vec::new();
    let active_variant_identity = format_ident!("__qubit_reflect_active_variant_identity");
    let source_variants = source_enum(&declaration);
    let active_variant_arms = source_variants.iter().enumerate().map(|(index, variant)| {
        let name = &variant.ident;
        let pattern = match &variant.fields {
            syn::Fields::Unit => quote!(Self::#name),
            syn::Fields::Unnamed(_) => quote!(Self::#name(..)),
            syn::Fields::Named(_) => quote!(Self::#name { .. }),
        };
        let cfg = super::generics::variant_cfg_attributes(&declaration, index);
        let name = name.to_string();
        quote! {
            #(#cfg)*
            #pattern => #facade::__private::codegen_v4::access::VariantIdentity {
                owner: ::std::any::TypeId::of::<Self>(),
                index: #index,
                name: #name,
            },
        }
    });
    methods.push(quote! {
        fn #active_variant_identity(value: &Self) -> #facade::__private::codegen_v4::access::VariantIdentity {
            match value { #(#active_variant_arms)* }
        }
    });
    for variant in declaration.variants.iter().filter(|variant| {
        !variant
            .attributes
            .iter()
            .any(|attribute| attribute.name == HelperName::Skip)
    }) {
        let index = variant.index;
        let variant_name = &variant.name;
        let active = format_ident!("is_variant_{index}");
        let static_variant_metadata_fn = format_ident!("static_variant_metadata_{index}");
        let cfg = super::generics::variant_cfg_attributes(&declaration, index);
        let variant_pattern = match variant.kind {
            VariantKindIr::Unit => quote!(Self::#variant_name),
            VariantKindIr::Tuple => quote!(Self::#variant_name(..)),
            VariantKindIr::Struct => quote!(Self::#variant_name { .. }),
        };
        methods.push(quote! {
            #(#cfg)*
            fn #active(value: &Self) -> bool { matches!(value, #variant_pattern) }
            #(#cfg)*
            fn #static_variant_metadata_fn() -> &'static #facade::__private::codegen_v4::access::VariantMetadata {
                <Self as #facade::__private::codegen_v4::descriptor::Reflect>::__reflect_registration()
                    .variant(#index).expect("derived variant metadata must exist")
            }
        });
        let fields: Vec<_> = variant
            .fields
            .iter()
            .filter(|field| {
                !field
                    .attributes
                    .iter()
                    .any(|attribute| attribute.name == HelperName::Skip)
            })
            .collect();
        let mut field_metadata = Vec::new();
        let mut construct_fields = Vec::new();
        for field in fields {
            let field_index = field.index;
            let get = format_ident!("get_variant_{index}_field_{field_index}");
            let get_mut = format_ident!("get_mut_variant_{index}_field_{field_index}");
            let ty = &field.ty.tokens;
            let binding = format_ident!("field_value");
            let (get_body, get_mut_body) = if let Some(field_name) = &field.name {
                (
                    quote!(match value { Self::#variant_name { #field_name: #binding, .. } => #binding, _ => ::core::unreachable!("field is only active for its variant") }),
                    quote!(match value { Self::#variant_name { #field_name: #binding, .. } => #binding, _ => ::core::unreachable!("field is only active for its variant") }),
                )
            } else {
                (
                    tuple_field_patterns(&declaration, variant.index, field_index, variant_name, &binding),
                    tuple_field_patterns(&declaration, variant.index, field_index, variant_name, &binding),
                )
            };
            let cfg_field = super::generics::field_cfg_attributes(&declaration, Some(variant.index), field_index);
            methods.push(quote! {
                #(#cfg)*
                #(#cfg_field)*
                fn #get(value: &Self) -> & #ty {
                    #get_body
                }
                #(#cfg)*
                #(#cfg_field)*
                fn #get_mut(value: &mut Self) -> &mut #ty {
                    #get_mut_body
                }
            });
            let source_name = field
                .name
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_else(|| field_index.to_string());
            let visibility = super::structs::v4_visibility(&field.visibility, &facade, field.span);
            let expression = super::expression_codegen::type_expression(&field.ty, &environment, &facade);
            let adapter = quote!(::std::boxed::Box::leak(::std::boxed::Box::new(
                #facade::__private::codegen_v4::access::TypedFieldAdapter::<Self, #ty>::for_variant(
                    Self::#get, Self::#get_mut, Self::#active_variant_identity,
                )
            )));
            let local_dynamic = if super::structs::supports_construction(&field.ty, &owner_name) && cfg_field.is_empty()
            {
                quote!(.with_local_dynamic(#adapter))
            } else {
                TokenStream::new()
            };
            let thread_safe_dynamic = if thread_safe_construction {
                quote!(.with_thread_safe_dynamic(#adapter))
            } else {
                TokenStream::new()
            };
            let concrete_type = if super::structs::supports_reflection(&field.ty, &owner_name) && cfg_field.is_empty() {
                quote!(.with_concrete_type::<#ty>())
            } else {
                TokenStream::new()
            };
            let access = quote!(#facade::__private::codegen_v4::access::FieldAccess::new(true, true, true, true));
            field_metadata.push(quote! {
                #(#cfg_field)*
                #facade::__private::codegen_v4::access::FieldMetadata::typed_variant::<Self, #ty>(
                    #field_index, #source_name, #visibility, #expression, #adapter,
                    Self::#static_variant_metadata_fn, #access,
                ) #concrete_type #local_dynamic #thread_safe_dynamic
            });
            let constructible = constructible_variants.contains(&index);
            let field_policy = if constructible {
                quote!(#facade::__private::codegen_v4::construct::ConstructionFieldPolicy::Required)
            } else {
                quote!(#facade::__private::codegen_v4::construct::ConstructionFieldPolicy::Unavailable(
                    #facade::__private::codegen_v4::construct::ConstructionUnavailableReason::FieldNotReflectable,
                ))
            };
            let update_policy = if constructible {
                quote!(#facade::__private::codegen_v4::construct::UpdateFieldPolicy::Replaceable)
            } else {
                quote!(#facade::__private::codegen_v4::construct::UpdateFieldPolicy::Unavailable(
                    #facade::__private::codegen_v4::construct::UpdateUnavailableReason::FieldNotReplaceable,
                ))
            };
            construct_fields.push(quote! {
                #(#cfg_field)*
                #facade::__private::codegen_v4::construct::ConstructField::typed::<#ty>(
                    #source_name, #visibility, #field_policy, #update_policy,
                )
            });
        }
        let shape = match variant.kind {
            VariantKindIr::Unit => {
                quote!(#facade::__private::codegen_v4::access::VariantShape::Unit)
            }
            VariantKindIr::Tuple => {
                quote!(#facade::__private::codegen_v4::access::VariantShape::Tuple)
            }
            VariantKindIr::Struct => {
                quote!(#facade::__private::codegen_v4::access::VariantShape::Struct)
            }
        };
        let variant_visibility = super::structs::v4_visibility(&declaration.visibility, &facade, declaration.span);
        let variant_name_text = variant_name.to_string();
        let origin = if variant.discriminant.is_some() {
            quote!(#facade::__private::codegen_v4::access::DiscriminantOrigin::Explicit)
        } else {
            quote!(#facade::__private::codegen_v4::access::DiscriminantOrigin::Implicit)
        };
        let numeric = numeric_discriminant_v4(&name, variant_name, integer_repr, &facade);
        let variant_discriminant =
            quote!(#facade::__private::codegen_v4::access::VariantDiscriminant::new(#origin, #numeric));
        variant_metadata.push(quote! {
            #(#cfg)*
            #facade::__private::codegen_v4::access::VariantMetadata::new(
                #index, #variant_name_text, #shape, #variant_visibility, #variant_discriminant,
                ::std::boxed::Box::leak(::std::vec![#(#field_metadata),*].into_boxed_slice()),
                ::std::boxed::Box::leak(::std::boxed::Box::new(
                    #facade::__private::codegen_v4::access::TypedVariantAdapter::<Self>::new(Self::#active)
                )),
            )
        });
        let construction_shape = match variant.kind {
            VariantKindIr::Unit => {
                quote!(#facade::__private::codegen_v4::construct::ConstructionShape::Unit)
            }
            VariantKindIr::Tuple => {
                quote!(#facade::__private::codegen_v4::construct::ConstructionShape::Positional)
            }
            VariantKindIr::Struct => {
                quote!(#facade::__private::codegen_v4::construct::ConstructionShape::Named)
            }
        };
        let (provider_methods, providers, availability) = enum_variant_provider(
            variant,
            &facade,
            constructible_variants.contains(&index),
            thread_safe_construction,
        );
        methods.push(provider_methods);
        construction_plans.push(quote! {
            #(#cfg)*
            #facade::__private::codegen_v4::construct::ConstructionPlan::for_variant::<Self>(
                #index, #construction_shape,
                ::std::boxed::Box::leak(::std::vec![#(#construct_fields),*].into_boxed_slice()),
                #providers,
                #availability,
            )
        });
    }
    let type_definition_ident = format_ident!("__qubit_reflect_type_definition");
    let definition_fn = format_ident!("{}_definition_registration", module);
    let generic_definition =
        super::expression_codegen::generic_definition(&declaration.generics, declaration.span, &facade);
    let generic_arguments =
        super::expression_codegen::generic_arguments(&declaration.generics, &type_definition_ident, &facade);
    let type_definition_and_arguments = if declaration.generics.params.is_empty() {
        let rust_name = name.to_string();
        quote!({
            let generic_definition = ::std::boxed::Box::leak(::std::boxed::Box::new(#generic_definition));
            let #type_definition_ident: &'static #facade::__private::codegen_v4::expression::TypeDefinitionMetadata = ::std::boxed::Box::leak(::std::boxed::Box::new(
                #facade::__private::codegen_v4::expression::TypeDefinitionMetadata::new::<#module::#marker>(
                    #rust_name,
                    concat!(module_path!(), "::", stringify!(#name)),
                    #facade::__private::codegen_v4::expression::TypeDefinitionKind::Enum,
                    generic_definition,
                ),
            ));
            let generic_arguments: &'static [#facade::__private::codegen_v4::expression::GenericArgumentMetadata] = #generic_arguments;
            (::core::option::Option::Some(#type_definition_ident), generic_arguments)
        })
    } else {
        quote!({
            let #type_definition_ident = #facade::__private::codegen_v4::registration::type_definition_metadata(#definition_fn());
            let generic_arguments: &'static [#facade::__private::codegen_v4::expression::GenericArgumentMetadata] = #generic_arguments;
            (::core::option::Option::Some(#type_definition_ident), generic_arguments)
        })
    };
    let type_submission = if declaration.generics.params.is_empty() {
        quote!(#facade::__private::codegen_v4::registration::submit_type!(#name);)
    } else {
        let registration_fn = format_ident!("{}_registration", module);
        let capability_fn = format_ident!("__qubit_reflect_v4_definition_capability_{}", name);
        let rust_name = name.to_string();
        quote! {
            #[doc(hidden)]
            fn #definition_fn() -> &'static #facade::__private::codegen_v4::registration::TypeDefinitionRegistration<#module::#marker> {
                static VALUE: ::std::sync::OnceLock<
                    ::std::boxed::Box<#facade::__private::codegen_v4::registration::TypeDefinitionRegistration<#module::#marker>>,
                > = ::std::sync::OnceLock::new();
                VALUE.get_or_init(|| {
                    let generics = ::std::boxed::Box::leak(::std::boxed::Box::new(#generic_definition));
                    ::std::boxed::Box::new(
                        #facade::__private::codegen_v4::registration::TypeDefinitionRegistration::new(
                            #rust_name,
                            concat!(module_path!(), "::", stringify!(#name)),
                            #facade::__private::codegen_v4::expression::TypeDefinitionKind::Enum,
                            generics,
                        ),
                    )
                })
            }
            #[doc(hidden)]
            fn #registration_fn() -> #facade::__private::codegen_v4::registration::Registration {
                #facade::__private::codegen_v4::registration::Registration::type_definition(#definition_fn())
            }
            #[doc(hidden)]
            #[allow(non_snake_case)]
            pub fn #capability_fn<C: #facade::capability::CapabilitySpec>(adapter: C::Adapter) -> #facade::capability::CapabilityRegistration {
                #facade::capability::CapabilityRegistration::for_type_definition::<#module::#marker, C>(adapter)
            }
            #facade::__private::codegen_v4::registration::submit_type_definition!(#rust_name, #registration_fn);
        }
    };
    Ok(quote! {
        #[allow(non_camel_case_types)]
        mod #module { pub struct #marker; }
        impl #impl_generics #name #type_generics #where_clause {
            #(#methods)*
        }
        impl #impl_generics #facade::__private::codegen_v4::descriptor::Reflect for #name #type_generics #where_clause {
            fn __reflect_registration() -> &'static #facade::__private::codegen_v4::descriptor::TypeRegistration<Self> {
                #facade::__private::codegen_v4::descriptor::TypeRegistration::<Self>::get_or_init_with(|| {
                    let (type_definition, generic_arguments) = #type_definition_and_arguments;
                    #facade::__private::codegen_v4::descriptor::TypeRegistration::<Self>::with_shape(
                        ::std::boxed::Box::leak(::std::boxed::Box::new(
                            #facade::__private::codegen_v4::access::TypeKindMetadata::Enum(
                            ::std::boxed::Box::leak(::std::vec![#(#variant_metadata),*].into_boxed_slice())
                            )
                        )),
                        type_definition,
                        ::std::boxed::Box::leak(::std::vec![#(#construction_plans),*].into_boxed_slice()),
                    ).with_generic_arguments(generic_arguments)
                })
            }
        }
        #type_submission
    })
}

/// Encodes a supported integer representation as a runtime discriminant.
///
/// Returns `None` when the source enum has no supported integer `repr`.
///
/// # Parameters
///
/// - `enum_name`: Source enum identifier used in the generated cast.
/// - `variant_name`: Variant identifier supplying the diagnostic span.
/// - `repr`: Integer representation name, if one was declared.
/// - `facade`: Runtime facade path used in the generated expression.
#[allow(dead_code)]
fn numeric_discriminant_v4(
    enum_name: &Ident,
    variant_name: &Ident,
    repr: Option<&str>,
    facade: &TokenStream,
) -> TokenStream {
    let Some(repr) = repr else {
        return quote!(::core::option::Option::None);
    };
    let variant = match repr {
        "i8" => quote!(I8),
        "i16" => quote!(I16),
        "i32" => quote!(I32),
        "i64" => quote!(I64),
        "i128" => quote!(I128),
        "isize" => quote!(Isize),
        "u8" => quote!(U8),
        "u16" => quote!(U16),
        "u32" => quote!(U32),
        "u64" => quote!(U64),
        "u128" => quote!(U128),
        "usize" => quote!(Usize),
        _ => return quote!(::core::option::Option::None),
    };
    let repr = Ident::new(repr, variant_name.span());
    quote!(::core::option::Option::Some(#facade::__private::codegen_v4::access::NumericDiscriminant::#variant(
        #enum_name::#variant_name as #repr
    )))
}

/// Returns the source fields for a variant using its source-order index.
///
/// # Parameters
///
/// - `declaration`: Enum declaration retaining its original token stream.
/// - `variant_index`: Source-order index of the requested variant.
fn source_variant_fields(declaration: &TypeDeclarationIr, variant_index: usize) -> syn::Fields {
    let input = source_enum(declaration);
    input
        .get(variant_index)
        .expect("variant indices follow source order")
        .fields
        .clone()
}

/// Parses the retained declaration tokens and returns the source enum variants.
///
/// # Parameters
///
/// - `declaration`: Parsed IR containing the retained enum declaration.
fn source_enum(declaration: &TypeDeclarationIr) -> Vec<syn::Variant> {
    let input: DeriveInput =
        parse2(declaration.retained_tokens.clone()).expect("the parser retains a valid enum declaration");
    let syn::Data::Enum(data) = input.data else {
        unreachable!("enum expansion receives an enum declaration");
    };
    data.variants.into_iter().collect()
}

/// Builds tuple-variant accessors that account for source fields removed by
/// conditional compilation. Local macros advance the prefix without generating
/// every combination because Rust does not permit cfg attributes on individual
/// tuple-pattern elements.
///
/// # Parameters
///
/// - `declaration`: Parsed source declaration that retains conditional fields.
/// - `variant_index`: Source-order index of the variant being matched.
/// - `field_index`: Source-order index of the target field.
/// - `variant_name`: Name used to construct the variant pattern.
/// - `binding`: Identifier bound to the target field.
fn tuple_field_patterns(
    declaration: &TypeDeclarationIr,
    variant_index: usize,
    field_index: usize,
    variant_name: &Ident,
    binding: &Ident,
) -> TokenStream {
    let final_macro = format_ident!("__qbr_enum_tuple_pattern_final_{}_{}", variant_index, field_index);
    let mut definitions = vec![quote! {
        macro_rules! #final_macro {
            ($value:expr, $binding:ident; $($prefix:tt)*) => {
                #[allow(unreachable_patterns)]
                match $value {
                    Self::#variant_name($($prefix)* $binding, ..) => $binding,
                    _ => ::core::unreachable!("field is only active for its variant"),
                }
            };
        }
    }];
    for source_index in (0..field_index).rev() {
        let cfg = super::generics::field_cfg_attributes(declaration, Some(variant_index), source_index);
        let current = format_ident!(
            "__qbr_enum_tuple_pattern_step_{}_{}_{}",
            variant_index,
            field_index,
            source_index
        );
        let next = if source_index + 1 == field_index {
            final_macro.clone()
        } else {
            format_ident!(
                "__qbr_enum_tuple_pattern_step_{}_{}_{}",
                variant_index,
                field_index,
                source_index + 1
            )
        };
        let append = quote!(#next!($value, $binding; $($prefix)* _,));
        if cfg.is_empty() {
            definitions.push(quote! {
                macro_rules! #current {
                    ($value:expr, $binding:ident; $($prefix:tt)*) => { #append };
                }
            });
        } else {
            let predicate = super::generics::field_presence_predicate(&cfg);
            let omit = quote!(#next!($value, $binding; $($prefix)*));
            definitions.push(quote! {
                #[cfg(#predicate)]
                macro_rules! #current {
                    ($value:expr, $binding:ident; $($prefix:tt)*) => { #append };
                }
                #[cfg(not(#predicate))]
                macro_rules! #current {
                    ($value:expr, $binding:ident; $($prefix:tt)*) => { #omit };
                }
            });
        }
    }
    let entry = if field_index == 0 {
        final_macro
    } else {
        format_ident!("__qbr_enum_tuple_pattern_step_{}_{}_0", variant_index, field_index)
    };
    quote! {
        #(#definitions)*
        #entry!(value, #binding;)
    }
}

/// Reports whether a source variant contains a field marked `reflect(skip)`.
///
/// # Parameters
///
/// - `declaration`: Enum declaration containing the source attributes.
/// - `variant_index`: Source-order index of the variant to inspect.
fn has_skipped_source_field(declaration: &TypeDeclarationIr, variant_index: usize) -> bool {
    source_variant_fields(declaration, variant_index).iter().any(|field| {
        field.attrs.iter().any(|attribute| {
            attribute.path().is_ident("reflect")
                && attribute
                    .parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
                    .is_ok_and(|items| items.iter().any(|item| item.path().is_ident("skip")))
        })
    })
}

/// Builds constructor and update providers for one reflected enum variant.
///
/// # Parameters
///
/// - `variant`: Reflected variant supplying names and field types.
/// - `facade`: Runtime facade path for generated provider references.
/// - `constructible`: Whether all source fields can be constructed.
/// - `thread_safe`: Whether to emit the thread-safe provider as well.
fn enum_variant_provider(
    variant: &VariantIr,
    facade: &TokenStream,
    constructible: bool,
    thread_safe: bool,
) -> (TokenStream, TokenStream, TokenStream) {
    if !constructible {
        return (
            TokenStream::new(),
            quote!(#facade::__private::codegen_v4::construct::ConstructionProviders::new::<Self>(::core::option::Option::None)),
            quote!(#facade::__private::codegen_v4::construct::ConstructionAvailability::Unavailable {
                reasons: ::std::vec![#facade::__private::codegen_v4::construct::ConstructionUnavailableReason::FieldNotReflectable].into_boxed_slice(),
            }),
        );
    }
    let (local_methods, local_provider) = enum_variant_provider_mode(variant, facade, "local", quote!(Local));
    if thread_safe {
        let (thread_safe_methods, thread_safe_provider) =
            enum_variant_provider_mode(variant, facade, "thread_safe", quote!(ThreadSafe));
        let providers = quote!({
            let providers = #facade::__private::codegen_v4::construct::ConstructionProviders::new::<Self>(::core::option::Option::Some(#local_provider));
            providers.with_thread_safe::<Self>(#thread_safe_provider)
        });
        return (
            quote!(#local_methods #thread_safe_methods),
            providers,
            quote!(#facade::__private::codegen_v4::construct::ConstructionAvailability::Available),
        );
    }
    (
        local_methods,
        quote!(#facade::__private::codegen_v4::construct::ConstructionProviders::new::<Self>(::core::option::Option::Some(#local_provider))),
        quote!(#facade::__private::codegen_v4::construct::ConstructionAvailability::Available),
    )
}

/// Builds the generated functions and provider for one execution mode.
///
/// # Parameters
///
/// - `variant`: Reflected variant supplying field metadata.
/// - `facade`: Runtime facade path for emitted types.
/// - `suffix`: Suffix distinguishing generated function names.
/// - `mode`: Runtime ownership mode used by the provider.
fn enum_variant_provider_mode(
    variant: &VariantIr,
    facade: &TokenStream,
    suffix: &str,
    mode: TokenStream,
) -> (TokenStream, TokenStream) {
    let variant_name = &variant.name;
    let index = variant.index;
    let construct_name = format_ident!("construct_variant_{index}_{suffix}");
    let update_name = format_ident!("update_variant_{index}_{suffix}");
    let fields: Vec<_> = variant.fields.iter().collect();
    let variables: Vec<_> = (0..fields.len())
        .map(|position| format_ident!("field_{position}"))
        .collect();
    let mut downcasts = Vec::new();
    for (position, (field, variable)) in fields.iter().zip(&variables).enumerate() {
        let ty = &field.ty.tokens;
        let position = syn::Index::from(position);
        downcasts.push(
            quote!(let #variable = fields.get_mut(#position).and_then(::core::option::Option::take)
            .expect("validated construction field must be present")
            .downcast::<#ty>().unwrap_or_else(|_| ::core::unreachable!("validated construction field type"));),
        );
    }
    let created_value = match variant.kind {
        VariantKindIr::Unit => quote!(Self::#variant_name),
        VariantKindIr::Tuple => quote!(Self::#variant_name(#(#variables),*)),
        VariantKindIr::Struct => {
            let field_names: Vec<_> = fields
                .iter()
                .map(|field| field.name.as_ref().expect("named variant field"))
                .collect();
            quote!(Self::#variant_name { #(#field_names: #variables),* })
        }
    };
    let methods = quote! {
        fn #construct_name(mut fields: ::std::vec::Vec<::core::option::Option<#facade::__private::codegen_v4::value::DynamicOwned<#facade::__private::codegen_v4::value::#mode>>>) -> Self {
            #(#downcasts)*
            #created_value
        }
        fn #update_name(value: Self, _fields: ::std::vec::Vec<::core::option::Option<#facade::__private::codegen_v4::value::DynamicOwned<#facade::__private::codegen_v4::value::#mode>>>) -> Self {
            value
        }
    };
    let provider = quote! {
        ::std::boxed::Box::leak(::std::boxed::Box::new(
            #facade::__private::codegen_v4::construct::ConstructProvider::<Self, #facade::__private::codegen_v4::value::#mode>::new(
                Self::#construct_name, Self::#update_name,
            )
        ))
    };
    (methods, provider)
}

/// Returns the unique supported representation hints in canonical order.
///
/// # Parameters
///
/// - `tokens`: Retained enum declaration tokens containing `repr` attributes.
#[must_use]
fn enum_representations(tokens: &TokenStream) -> Vec<EnumReprIr> {
    let Ok(input) = parse2::<DeriveInput>(tokens.clone()) else {
        return Vec::new();
    };
    let mut representations = Vec::new();
    for attribute in input.attrs.iter().filter(|attribute| attribute.path().is_ident("repr")) {
        let Meta::List(list) = &attribute.meta else {
            continue;
        };
        let Ok(values) = list.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated) else {
            continue;
        };
        representations.extend(values.iter().filter_map(parse_enum_representation));
    }
    representations.sort_unstable();
    representations.dedup();
    representations
}

/// Parses one compiler-validated `repr` component into structural metadata.
///
/// # Parameters
///
/// - `meta`: One representation path or alignment list.
///
/// # Returns
///
/// Returns the recognized representation, or `None` for unsupported metadata.
#[must_use]
fn parse_enum_representation(meta: &Meta) -> Option<EnumReprIr> {
    match meta {
        Meta::Path(path) if path.is_ident("Rust") => Some(EnumReprIr::Rust),
        Meta::Path(path) if path.is_ident("C") => Some(EnumReprIr::C),
        Meta::Path(path) if path.is_ident("transparent") => Some(EnumReprIr::Transparent),
        Meta::Path(path) if path.is_ident("i8") => Some(EnumReprIr::I8),
        Meta::Path(path) if path.is_ident("i16") => Some(EnumReprIr::I16),
        Meta::Path(path) if path.is_ident("i32") => Some(EnumReprIr::I32),
        Meta::Path(path) if path.is_ident("i64") => Some(EnumReprIr::I64),
        Meta::Path(path) if path.is_ident("i128") => Some(EnumReprIr::I128),
        Meta::Path(path) if path.is_ident("isize") => Some(EnumReprIr::Isize),
        Meta::Path(path) if path.is_ident("u8") => Some(EnumReprIr::U8),
        Meta::Path(path) if path.is_ident("u16") => Some(EnumReprIr::U16),
        Meta::Path(path) if path.is_ident("u32") => Some(EnumReprIr::U32),
        Meta::Path(path) if path.is_ident("u64") => Some(EnumReprIr::U64),
        Meta::Path(path) if path.is_ident("u128") => Some(EnumReprIr::U128),
        Meta::Path(path) if path.is_ident("usize") => Some(EnumReprIr::Usize),
        Meta::List(list) if list.path.is_ident("align") => {
            let alignment = parse2::<LitInt>(list.tokens.clone()).ok()?;
            alignment.base10_parse().ok().map(EnumReprIr::Align)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use proc_macro2::TokenStream;
    use quote::quote;

    use super::expand;
    use super::tuple_field_patterns;
    use crate::expand::ExpansionContext;
    use crate::ir::DeclarationIr;
    use crate::ir::MacroKind;
    use crate::parse::parse_and_validate_declaration;

    #[test]
    fn test_enum_emission_uses_codegen_v4_only() {
        let parsed = parse_and_validate_declaration(
            MacroKind::Derive,
            TokenStream::new(),
            quote! {
                enum Fixture<T> {
                    Unit,
                    Value(T),
                    #[reflect(skip)]
                    Hidden { value: u8 },
                }
            },
        )
        .expect("the structural fixture should parse");
        let DeclarationIr::Type(declaration) = parsed.declaration else {
            panic!("the structural fixture should produce a type declaration");
        };
        let generated = expand(declaration, &ExpansionContext::for_tests())
            .expect("the structural fixture should expand")
            .to_string();

        assert!(generated.contains("codegen_v4"), "enum tokens must use the v4 protocol");
        assert!(
            !generated.contains(concat!("codegen_", "v3")),
            "enum tokens must not use the v3 protocol"
        );
        assert!(generated.contains("TypedFieldAdapter"));
        assert!(generated.contains("variant_metadata"));
        assert!(generated.contains("with_local_dynamic"));
        assert!(!generated.contains("with_thread_safe_dynamic"));
        for forbidden in ["TypeIdentity", "FragmentIdentity", "RuntimeIdentity", "inventory"] {
            assert!(
                !generated.contains(forbidden),
                "generated tokens must not mention {forbidden}"
            );
        }
    }

    #[test]
    fn test_skipped_source_variant_fields_preserve_patterns_and_disable_providers() {
        let parsed = parse_and_validate_declaration(
            MacroKind::Derive,
            TokenStream::new(),
            quote! {
                enum Fixture {
                    Named {
                        value: u8,
                        #[reflect(skip)]
                        internal: String,
                    },
                    Tuple(u8, #[reflect(skip)] String, u16),
                }
            },
        )
        .expect("the enum fixture should parse");
        let DeclarationIr::Type(declaration) = parsed.declaration else {
            panic!("the fixture should be an enum");
        };
        let generated = expand(declaration, &ExpansionContext::for_tests())
            .expect("the enum should expand")
            .to_string();

        assert!(generated.contains("ConstructionAvailability :: Unavailable"));
        assert!(!generated.contains("ConstructProvider"));
        assert!(generated.contains("__qbr_enum_tuple_pattern_final_1_0"));
        assert!(generated.contains("__qbr_enum_tuple_pattern_step_1_2_0"));
        assert!(!generated.contains("\"internal\""));
    }

    #[test]
    fn test_tuple_field_pattern_expansion_is_linear_for_shared_conditions() {
        let mut fields = quote!();
        for _ in 0..20 {
            fields.extend(quote!(
                #[cfg(feature = "shared")]
                u8,
            ));
        }
        fields.extend(quote!(u16,));
        let parsed = parse_and_validate_declaration(
            MacroKind::Derive,
            TokenStream::new(),
            quote! { enum Fixture { Tuple(#fields) } },
        )
        .expect("the conditional tuple fixture should parse");
        let DeclarationIr::Type(declaration) = parsed.declaration else {
            panic!("the fixture should be an enum");
        };

        let generated = tuple_field_patterns(
            &declaration,
            0,
            20,
            &syn::Ident::new("Tuple", proc_macro2::Span::call_site()),
            &syn::Ident::new("field_value", proc_macro2::Span::call_site()),
        )
        .to_string();
        let branch_count = generated
            .matches("macro_rules ! __qbr_enum_tuple_pattern_step_0_20_")
            .count();
        assert_eq!(
            branch_count, 40,
            "each optional source field emits two local macro branches"
        );
        assert!(generated.contains("__qbr_enum_tuple_pattern_final_0_20"));
    }

    #[test]
    fn test_tuple_field_pattern_expansion_keeps_fixed_and_conditional_prefixes() {
        let parsed = parse_and_validate_declaration(
            MacroKind::Derive,
            TokenStream::new(),
            quote! {
                enum Fixture {
                    Tuple(u8, #[cfg(feature = "left")] u16, u32, #[cfg(feature = "right")] u64, u128),
                }
            },
        )
        .expect("the mixed conditional tuple fixture should parse");
        let DeclarationIr::Type(declaration) = parsed.declaration else {
            panic!("the fixture should be an enum");
        };

        let generated = tuple_field_patterns(
            &declaration,
            0,
            4,
            &syn::Ident::new("Tuple", proc_macro2::Span::call_site()),
            &syn::Ident::new("field_value", proc_macro2::Span::call_site()),
        )
        .to_string();
        let branch_count = generated
            .matches("macro_rules ! __qbr_enum_tuple_pattern_step_0_4_")
            .count();
        assert_eq!(
            branch_count, 6,
            "fixed fields emit one branch and conditional fields emit two"
        );
        assert!(generated.contains("cfg (all (feature = \"left\"))"));
        assert!(generated.contains("cfg (not (all (feature = \"left\")))"));
        assert!(generated.contains("cfg (all (feature = \"right\"))"));
        assert!(generated.contains("__qbr_enum_tuple_pattern_final_0_4"));
    }
}
