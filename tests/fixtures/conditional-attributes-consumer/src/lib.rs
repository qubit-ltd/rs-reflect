use async_trait::async_trait;
use qubit_reflect::Reflect;
use qubit_reflect::ReflectImpl;
use serde::Serialize;

#[cfg(test)]
const ASYNC_TRAIT_PATH: &str = concat!(module_path!(), "::AsyncContract");

#[Reflect]
#[derive(Serialize)]
pub struct Record {
    #[cfg_attr(feature = "wire-names", serde(rename = "wire_label"))]
    pub label: String,
    #[cfg_attr(
        feature = "extra-members",
        cfg_attr(all(), serde(rename = "optional_wire"))
    )]
    #[cfg(feature = "extra-members")]
    pub optional: u8,
    #[reflect(skip)]
    pub serialization_only: bool,
}

#[Reflect]
#[derive(Serialize)]
pub struct TupleRecord(pub u8, #[cfg(feature = "extra-members")] u16, u32);

#[Reflect]
#[derive(Serialize)]
pub struct OrdinaryAttributeType {
    #[cfg_attr(feature = "wire-names", serde(rename = "ordinary_wire"))]
    pub value: u8,
}

#[Reflect]
#[derive(Serialize)]
pub enum Choice {
    Named {
        #[cfg_attr(feature = "wire-names", serde(rename = "wire_value"))]
        value: u8,
        #[cfg(feature = "extra-members")]
        extra: u16,
    },
    Tuple(u8, #[cfg(feature = "extra-members")] u16),
    #[cfg(feature = "extra-members")]
    Optional,
}

#[Reflect]
#[async_trait]
pub trait AsyncContract {
    async fn read(&self) -> u32;

    #[cfg(feature = "extra-members")]
    async fn optional(&self);

    #[cfg_attr(
        feature = "extra-members",
        cfg_attr(all(), reflect(skip), allow(dead_code))
    )]
    async fn reflection_only(&self);
}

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

    #[cfg_attr(
        feature = "extra-members",
        cfg_attr(all(), reflect(skip), allow(dead_code))
    )]
    async fn reflection_only(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use qubit_reflect::ReflectionContext;
    use qubit_reflect::TypeDescriptor;
    use qubit_reflect::construct::ConstructionAvailability;

    #[test]
    fn serde_attributes_and_reflection_only_skip_are_preserved() {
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
    fn named_and_tuple_enum_layouts_follow_feature_configuration() {
        let choice = TypeDescriptor::of::<Choice>();
        let serialized = serde_json::to_value(Choice::Named {
            value: 5,
            #[cfg(feature = "extra-members")]
            extra: 9,
        })
        .expect("enum serialization succeeds");
        #[cfg(feature = "wire-names")]
        assert_eq!(serialized["Named"]["wire_value"], 5);
        #[cfg(not(feature = "wire-names"))]
        assert_eq!(serialized["Named"]["value"], 5);
        let named = choice.variant("Named").expect("named variant exists");
        assert!(named.field("value").is_ok());
        #[cfg(feature = "extra-members")]
        assert!(named.field("extra").is_ok());
        #[cfg(not(feature = "extra-members"))]
        assert!(named.field("extra").is_err());
        let tuple = choice.variant("Tuple").expect("tuple variant exists");
        #[cfg(feature = "extra-members")]
        assert_eq!(tuple.fields().len(), 2);
        #[cfg(not(feature = "extra-members"))]
        assert_eq!(tuple.fields().len(), 1);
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
    fn async_trait_and_impl_macros_keep_the_active_reflected_members() {
        let context = ReflectionContext::global();
        context
            .initialize()
            .expect("trait and impl fragments initialize");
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
        let implementations = context
            .impl_definitions()
            .expect("impl metadata is available");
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
