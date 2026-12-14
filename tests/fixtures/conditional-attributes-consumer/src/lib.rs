// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================

//! Downstream consumer fixture for conditional and ordinary source attributes.

use async_trait::async_trait;
use qubit_reflect::Reflect;
use qubit_reflect::ReflectImpl;
use serde::Serialize;

#[cfg(test)]
const ASYNC_TRAIT_PATH: &str = concat!(module_path!(), "::AsyncContract");

/// Record whose serde and reflection views vary independently by feature.
#[Reflect]
#[derive(Serialize)]
pub struct Record {
    #[cfg_attr(feature = "wire-names", serde(rename = "wire_label"))]
    /// Label serialized under a feature-selected wire name.
    pub label: String,
    #[cfg_attr(feature = "extra-members", cfg_attr(all(), serde(rename = "optional_wire")))]
    #[cfg(feature = "extra-members")]
    /// Optional value present only when the `extra-members` feature is enabled.
    pub optional: u8,
    #[reflect(skip)]
    /// Value retained for serialization but omitted from reflection metadata.
    pub serialization_only: bool,
}

/// Tuple record used to check source indexes across conditional fields.
#[Reflect]
#[derive(Serialize)]
pub struct TupleRecord(
    /// Always-present first source field.
    pub u8,
    /// Feature-gated middle source field.
    #[cfg(feature = "extra-members")]
    u16,
    /// Always-present final source field.
    u32,
);

/// Type whose serde rename attribute does not change structural reflection.
#[Reflect]
#[derive(Serialize)]
pub struct OrdinaryAttributeType {
    #[cfg_attr(feature = "wire-names", serde(rename = "ordinary_wire"))]
    /// Value serialized with an optional wire name.
    pub value: u8,
}

/// Enum used to validate conditional named, tuple, and unit variants.
#[Reflect]
#[derive(Serialize)]
pub enum Choice {
    /// Variant with named fields.
    Named {
        #[cfg_attr(feature = "wire-names", serde(rename = "wire_value"))]
        /// Value serialized under a feature-selected wire name.
        value: u8,
        #[cfg(feature = "extra-members")]
        /// Field present only with the `extra-members` feature.
        extra: u16,
        #[cfg(feature = "nested-enum-members")]
        #[cfg_attr(feature = "nested-enum-members", cfg_attr(all(), cfg(feature = "extra-members")))]
        #[cfg_attr(feature = "wire-names", serde(rename = "nested_wire"))]
        /// Field included by the recursively evaluated enum-member condition.
        nested: u32,
    },
    /// Variant with positional fields.
    Tuple(
        /// Always-present first payload value.
        u8,
        /// Feature-gated second payload value.
        #[cfg(feature = "extra-members")]
        u16,
        /// Third payload value included by the recursively evaluated condition.
        #[cfg(feature = "nested-enum-members")]
        #[cfg_attr(feature = "nested-enum-members", cfg_attr(all(), cfg(feature = "extra-members")))]
        u32,
    ),
    /// Variant included by the recursively evaluated enum-member condition.
    #[cfg(feature = "nested-enum-members")]
    #[cfg_attr(feature = "nested-enum-members", cfg_attr(all(), cfg(feature = "extra-members")))]
    Nested {
        /// Value serialized under a feature-selected wire name.
        #[cfg_attr(feature = "wire-names", serde(rename = "nested_variant_wire"))]
        value: u8,
    },
    /// Unit variant present only with the `extra-members` feature.
    #[cfg(feature = "extra-members")]
    Optional,
}

/// Async trait whose methods carry conditional and reflection-only attributes.
#[Reflect]
#[async_trait]
pub trait AsyncContract {
    /// Returns the service's stable read value.
    async fn read(&self) -> u32;

    #[cfg(feature = "extra-members")]
    /// Optional async operation present with the `extra-members` feature.
    async fn optional(&self);

    #[cfg_attr(feature = "extra-members", cfg_attr(all(), reflect(skip), allow(dead_code)))]
    /// Async method omitted from reflection when `extra-members` is enabled.
    async fn reflection_only(&self);
}

/// Concrete implementation used by the async trait metadata fixture.
#[Reflect]
pub struct Service;

#[ReflectImpl]
#[async_trait]
impl AsyncContract for Service {
    async fn read(&self) -> u32 {
        7
    }

    #[cfg(feature = "extra-members")]
    async fn optional(&self) {}

    #[cfg_attr(feature = "extra-members", cfg_attr(all(), reflect(skip), allow(dead_code)))]
    async fn reflection_only(&self) {}
}

#[cfg(test)]
mod tests {
    use qubit_reflect::ReflectionContext;
    use qubit_reflect::TypeDescriptor;
    use qubit_reflect::construct::ConstructionAvailability;

    use super::ASYNC_TRAIT_PATH;
    use super::Choice;
    use super::OrdinaryAttributeType;
    use super::Record;
    use super::TupleRecord;

    #[test]
    fn test_serde_attributes_and_reflection_only_skip_are_preserved() {
        let record = Record {
            label: "name".to_owned(),
            #[cfg(feature = "extra-members")]
            optional: 3,
            serialization_only: true,
        };
        let serialized = serde_json::to_value(&record).expect("serde serialization succeeds");
        #[cfg(feature = "wire-names")]
        assert_eq!(serialized["wire_label"], "name");
        #[cfg(not(feature = "wire-names"))]
        assert_eq!(serialized["label"], "name");
        assert_eq!(serialized["serialization_only"], true);
        #[cfg(feature = "extra-members")]
        assert_eq!(serialized["optional_wire"], 3);

        let ordinary = TypeDescriptor::of::<OrdinaryAttributeType>();
        assert_eq!(ordinary.fields().len(), 1);
        assert_eq!(
            ordinary.construction().availability(),
            ConstructionAvailability::Available
        );

        let fields = TypeDescriptor::of::<Record>().fields();
        assert!(fields.get("label").is_some());
        assert!(fields.get("serialization_only").is_none());
        #[cfg(feature = "extra-members")]
        assert!(fields.get("optional").is_some());
        #[cfg(not(feature = "extra-members"))]
        assert!(fields.get("optional").is_none());
    }

    #[test]
    fn test_named_and_tuple_enum_layouts_follow_feature_configuration() {
        let choice = TypeDescriptor::of::<Choice>();
        let serialized = serde_json::to_value(Choice::Named {
            value: 5,
            #[cfg(feature = "extra-members")]
            extra: 9,
            #[cfg(all(feature = "nested-enum-members", feature = "extra-members"))]
            nested: 12,
        })
        .expect("enum serialization succeeds");
        #[cfg(feature = "wire-names")]
        assert_eq!(serialized["Named"]["wire_value"], 5);
        #[cfg(not(feature = "wire-names"))]
        assert_eq!(serialized["Named"]["value"], 5);
        #[cfg(all(feature = "nested-enum-members", feature = "extra-members", feature = "wire-names"))]
        assert_eq!(serialized["Named"]["nested_wire"], 12);
        #[cfg(all(
            feature = "nested-enum-members",
            feature = "extra-members",
            not(feature = "wire-names")
        ))]
        assert_eq!(serialized["Named"]["nested"], 12);
        let named = choice.variant("Named").expect("named variant exists");
        assert!(named.field("value").is_ok());
        #[cfg(feature = "extra-members")]
        assert!(named.field("extra").is_ok());
        #[cfg(not(feature = "extra-members"))]
        assert!(named.field("extra").is_err());
        #[cfg(all(feature = "nested-enum-members", feature = "extra-members"))]
        assert!(named.field("nested").is_ok());
        #[cfg(not(all(feature = "nested-enum-members", feature = "extra-members")))]
        assert!(named.field("nested").is_err());
        let tuple = choice.variant("Tuple").expect("tuple variant exists");
        #[cfg(all(feature = "extra-members", feature = "nested-enum-members"))]
        assert_eq!(tuple.fields().len(), 3);
        #[cfg(all(feature = "extra-members", not(feature = "nested-enum-members")))]
        assert_eq!(tuple.fields().len(), 2);
        #[cfg(not(feature = "extra-members"))]
        assert_eq!(tuple.fields().len(), 1);
        let mut tuple_value = Choice::Tuple(
            1,
            #[cfg(feature = "extra-members")]
            2,
            #[cfg(all(feature = "nested-enum-members", feature = "extra-members"))]
            3,
        );
        let first = tuple.field("0").expect("first tuple field exists");
        assert_eq!(first.index(), 0);
        assert_eq!(
            *first
                .get::<Choice, u8>(&tuple_value)
                .expect("first field is readable"),
            1
        );
        *first
            .get_mut::<Choice, u8>(&mut tuple_value)
            .expect("first field is mutable") = 10;
        assert_eq!(
            *first
                .get::<Choice, u8>(&tuple_value)
                .expect("updated first field is readable"),
            10
        );
        #[cfg(feature = "extra-members")]
        {
            let second = tuple.field("1").expect("conditional tuple field exists");
            assert_eq!(second.index(), 1);
            assert_eq!(
                *second
                    .get::<Choice, u16>(&tuple_value)
                    .expect("conditional field is readable"),
                2
            );
            *second
                .get_mut::<Choice, u16>(&mut tuple_value)
                .expect("conditional field is mutable") = 20;
            assert_eq!(
                *second
                    .get::<Choice, u16>(&tuple_value)
                    .expect("updated conditional field is readable"),
                20
            );
        }
        #[cfg(all(feature = "nested-enum-members", feature = "extra-members"))]
        {
            let third = tuple.field("2").expect("nested conditional tuple field exists");
            assert_eq!(third.index(), 2);
            assert_eq!(
                *third
                    .get::<Choice, u32>(&tuple_value)
                    .expect("nested field is readable"),
                3
            );
            *third
                .get_mut::<Choice, u32>(&mut tuple_value)
                .expect("nested field is mutable") = 30;
            assert_eq!(
                *third
                    .get::<Choice, u32>(&tuple_value)
                    .expect("updated nested field is readable"),
                30
            );
        }
        #[cfg(all(feature = "nested-enum-members", feature = "extra-members"))]
        assert!(choice.variant("Nested").is_ok());
        #[cfg(not(all(feature = "nested-enum-members", feature = "extra-members")))]
        assert!(choice.variant("Nested").is_err());
        #[cfg(all(feature = "nested-enum-members", feature = "extra-members", feature = "wire-names"))]
        {
            let serialized =
                serde_json::to_value(Choice::Nested { value: 8 }).expect("nested enum serialization succeeds");
            assert_eq!(serialized["Nested"]["nested_variant_wire"], 8);
        }
        #[cfg(feature = "extra-members")]
        assert!(choice.variant("Optional").is_ok());
        #[cfg(not(feature = "extra-members"))]
        assert!(choice.variant("Optional").is_err());

        let tuple = TypeDescriptor::of::<TupleRecord>().fields();
        assert!(tuple.get("0").is_some());
        assert!(tuple.get("2").is_some());
        #[cfg(feature = "extra-members")]
        assert!(tuple.get("1").is_some());
        #[cfg(not(feature = "extra-members"))]
        assert!(tuple.get("1").is_none());
    }

    #[test]
    fn test_async_trait_and_impl_macros_keep_the_active_reflected_members() {
        let context = ReflectionContext::global();
        context.initialize().expect("trait and impl fragments initialize");
        let trait_definition = context
            .trait_definition_by_name(ASYNC_TRAIT_PATH)
            .expect("the async trait declaration is reflected");
        assert!(trait_definition.methods().get("read").is_some());
        #[cfg(feature = "extra-members")]
        assert!(trait_definition.methods().get("optional").is_some());
        #[cfg(not(feature = "extra-members"))]
        assert!(trait_definition.methods().get("optional").is_none());
        #[cfg(feature = "extra-members")]
        assert!(trait_definition.methods().get("reflection_only").is_none());
        #[cfg(not(feature = "extra-members"))]
        assert!(trait_definition.methods().get("reflection_only").is_some());
        let implementations = context.impl_definitions().expect("impl metadata is available");
        let implementation = implementations
            .iter()
            .find(|implementation| implementation.methods().get("read").is_some())
            .expect("the async impl declaration is reflected");
        #[cfg(feature = "extra-members")]
        assert!(implementation.methods().get("optional").is_some());
        #[cfg(not(feature = "extra-members"))]
        assert!(implementation.methods().get("optional").is_none());
        #[cfg(feature = "extra-members")]
        assert!(implementation.methods().get("reflection_only").is_none());
        #[cfg(not(feature = "extra-members"))]
        assert!(implementation.methods().get("reflection_only").is_some());
    }
}
