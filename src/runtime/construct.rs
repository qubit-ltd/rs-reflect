// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================

#![allow(unsafe_code)]

//! Runtime validation, execution, and input recovery for reflected
//! construction.

// Construction failures return the original input so callers can recover and
// retry without cloning or boxing the supplied values.
#![allow(clippy::result_large_err)]

mod binding;
pub(crate) mod input;
mod recovery;
mod schema;

pub(crate) use input::ConstructionInput;
pub(crate) use input::NamedFields;
pub(crate) use input::PositionalFields;
pub(crate) use input::UnitFields;
pub(crate) use input::UpdateInput;
pub(crate) use recovery::ConstructionFailure;
pub(crate) use recovery::RecoveredConstructionInput;
pub(crate) use recovery::UpdateFailure;
pub use schema::ConstructField;
pub(crate) use schema::ConstructProvider;
#[cfg(test)]
pub(crate) use schema::ConstructVisibility;
pub use schema::ConstructionAvailability;
pub(crate) use schema::ConstructionDescriptor;
pub(crate) use schema::ConstructionError;
pub use schema::ConstructionFieldPolicy;
pub(crate) use schema::ConstructionMode;
pub use schema::ConstructionPlan;
pub use schema::ConstructionProviders;
pub use schema::ConstructionShape;
pub(crate) use schema::ConstructionTarget;
pub(crate) use schema::ConstructionTargetKind;
pub use schema::ConstructionUnavailableReason;
pub(crate) use schema::UpdateError;
pub use schema::UpdateFieldPolicy;
pub use schema::UpdateUnavailableReason;
#[cfg(test)]
pub(crate) use schema::resolve_plan;
#[cfg(test)]
pub(crate) use schema::resolve_variant_plan;

use self::binding::Binding;
use self::input::ConstructionInputValue;
use self::input::InputEntryRef;
use crate::runtime::descriptor::TypeDescriptor;
use crate::runtime::descriptor::VariantDescriptor;
use crate::runtime::descriptor::type_kind::TypeKindMetadata;
use crate::runtime::value::DynamicOwned;
use crate::runtime::value::TypeMismatch;
use crate::runtime::value::ValueFor;
use crate::runtime::value::ValueMode;

/// Selects the plan whose target identity, kind, and variant match the request.
///
/// # Parameters
///
/// - `plans`: Construction plans available in the reflection context.
/// - `target`: Target identity, kind, and optional variant to resolve.
fn resolve_target_plan<'ctx>(
    plans: &[ConstructionDescriptor<'ctx>],
    target: ConstructionTarget,
) -> Option<ConstructionDescriptor<'ctx>> {
    let target_identity = target.identity();
    plans.iter().copied().find(|plan| {
        let plan_target = plan.target();
        plan_target.kind == target.kind
            && plan_target.identity().type_id == target_identity.type_id
            && plan_target.variant_index == target.variant_index
    })
}

impl<'ctx> TypeDescriptor<'ctx> {
    /// Resolves this descriptor's plan while preserving context lookup errors.
    pub(crate) fn try_construction_runtime(
        self,
    ) -> Result<ConstructionDescriptor<'ctx>, crate::runtime::error::ContextError> {
        let plans = self.construction_plans()?;
        let target = ConstructionTarget::for_runtime(self.type_identity(), ConstructionTargetKind::Struct, None);
        Ok(resolve_target_plan(&plans, target).unwrap_or_else(|| self.unavailable_construction_runtime()))
    }
    /// Returns construction capabilities for this reflected struct descriptor.
    ///
    /// An unavailable descriptor is returned when the type has no generated
    /// provider, so callers can inspect its shape and reason before attempting
    /// construction.
    pub(crate) fn construction_runtime(self) -> ConstructionDescriptor<'ctx> {
        let plans = self.construction_plans().unwrap_or_default();
        let target = ConstructionTarget::for_runtime(self.type_identity(), ConstructionTargetKind::Struct, None);
        if let Some(plan) = resolve_target_plan(&plans, target) {
            return plan;
        }
        self.unavailable_construction_runtime()
    }

    /// Builds an unavailable descriptor using the type's known shape metadata.
    fn unavailable_construction_runtime(self) -> ConstructionDescriptor<'ctx> {
        let shape_metadata = self.shape_metadata().copied();
        let shape = self.construction_shape_metadata().unwrap_or(match shape_metadata {
            Some(TypeKindMetadata::Struct(fields)) if !fields.is_empty() => ConstructionShape::Named,
            Some(TypeKindMetadata::Tuple(_)) => ConstructionShape::Positional,
            _ => ConstructionShape::Unit,
        });
        let kind = match shape_metadata {
            Some(TypeKindMetadata::Struct(_) | TypeKindMetadata::Tuple(_)) => ConstructionTargetKind::Struct,
            _ => ConstructionTargetKind::Unsupported,
        };
        ConstructionDescriptor::unavailable(
            ConstructionTarget::for_runtime(self.type_identity(), kind, None),
            shape,
            &[],
            ConstructionUnavailableReason::NoProvider,
        )
    }
}

impl<'ctx> VariantDescriptor<'ctx> {
    /// Resolves this variant's plan while preserving context lookup errors.
    pub(crate) fn try_construction_runtime(
        self,
    ) -> Result<ConstructionDescriptor<'ctx>, crate::runtime::error::ContextError> {
        let owner = self.declaring_type();
        let plans = owner.construction_plans()?;
        let target = ConstructionTarget::for_runtime(
            owner.type_identity(),
            ConstructionTargetKind::Variant,
            Some(self.index()),
        );
        Ok(resolve_target_plan(&plans, target).unwrap_or_else(|| self.unavailable_construction_runtime()))
    }
    /// Returns construction capabilities for this explicitly selected variant.
    pub(crate) fn construction_runtime(self) -> ConstructionDescriptor<'ctx> {
        let owner = self.declaring_type();
        let plans = owner.construction_plans().unwrap_or_default();
        let target = ConstructionTarget::for_runtime(
            owner.type_identity(),
            ConstructionTargetKind::Variant,
            Some(self.index()),
        );
        if let Some(plan) = resolve_target_plan(&plans, target) {
            return plan;
        }
        self.unavailable_construction_runtime()
    }

    /// Builds an unavailable descriptor using this variant's shape.
    fn unavailable_construction_runtime(self) -> ConstructionDescriptor<'ctx> {
        let owner = self.declaring_type();
        let shape = match self.shape() {
            crate::runtime::descriptor::variant::VariantShape::Struct => ConstructionShape::Named,
            crate::runtime::descriptor::variant::VariantShape::Tuple => ConstructionShape::Positional,
            crate::runtime::descriptor::variant::VariantShape::Unit => ConstructionShape::Unit,
        };
        ConstructionDescriptor::unavailable(
            ConstructionTarget::for_runtime(
                owner.type_identity(),
                ConstructionTargetKind::Variant,
                Some(self.index()),
            ),
            shape,
            &[],
            ConstructionUnavailableReason::NoProvider,
        )
    }
}

impl<'ctx> ConstructionDescriptor<'ctx> {
    /// Returns the plan required to execute construction or update operations.
    fn required_plan(&self) -> &'ctx ConstructionPlan {
        self.plan.expect("construction execution requires a provider plan")
    }

    /// Constructs a concrete value after validating its input and target type.
    ///
    /// # Type Parameters
    /// - `T`: concrete Rust type to construct.
    /// - `M`: value storage mode used by the provider.
    /// - `I`: construction input representation.
    ///
    /// # Parameters
    /// - `input`: named, positional, or unit input values for the target.
    pub(crate) fn construct<T, M, I>(self, input: I) -> Result<T, ConstructionFailure<M>>
    where
        T: ValueFor<M>,
        M: ConstructionMode,
        I: ConstructionInput<M>,
    {
        if self.target().kind == ConstructionTargetKind::Unsupported {
            return Err(ConstructionFailure::new(
                ConstructionError::WrongTargetKind,
                input.into_input(),
            ));
        }
        if self.plan.is_none() {
            return Err(ConstructionFailure::new(
                ConstructionError::Unavailable(self.availability()),
                input.into_input(),
            ));
        }
        if self.required_plan().target.kind == ConstructionTargetKind::Unsupported {
            return Err(ConstructionFailure::new(
                ConstructionError::WrongTargetKind,
                input.into_input(),
            ));
        }
        let expected = self.required_plan().target.identity();
        let actual = T::identity();
        if expected.type_id != actual.type_id {
            return Err(ConstructionFailure::new(
                ConstructionError::TargetTypeMismatch(TypeMismatch::new(expected, actual)),
                input.into_input(),
            ));
        }
        self.construct_inner(input.into_input(), false)
    }

    /// Constructs a value while bypassing reflected field visibility checks.
    ///
    /// # Safety
    /// The caller must uphold invariants protected by private or restricted
    /// fields.
    ///
    /// # Type Parameters
    /// - `T`: concrete Rust type to construct.
    /// - `M`: value storage mode used by the provider.
    /// - `I`: construction input representation.
    ///
    /// # Parameters
    /// - `input`: construction input values for the target.
    pub(crate) unsafe fn construct_unchecked<T, M, I>(self, input: I) -> Result<T, ConstructionFailure<M>>
    where
        T: ValueFor<M>,
        M: ConstructionMode,
        I: ConstructionInput<M>,
    {
        if self.target().kind == ConstructionTargetKind::Unsupported {
            return Err(ConstructionFailure::new(
                ConstructionError::WrongTargetKind,
                input.into_input(),
            ));
        }
        if self.plan.is_none() {
            return Err(ConstructionFailure::new(
                ConstructionError::Unavailable(self.availability()),
                input.into_input(),
            ));
        }
        if self.required_plan().target.kind == ConstructionTargetKind::Unsupported {
            return Err(ConstructionFailure::new(
                ConstructionError::WrongTargetKind,
                input.into_input(),
            ));
        }
        let expected = self.required_plan().target.identity();
        let actual = T::identity();
        if expected.type_id != actual.type_id {
            return Err(ConstructionFailure::new(
                ConstructionError::TargetTypeMismatch(TypeMismatch::new(expected, actual)),
                input.into_input(),
            ));
        }
        self.construct_inner(input.into_input(), true)
    }

    /// Validates input and invokes the provider for a concrete value.
    ///
    /// # Type Parameters
    /// - `T`: concrete Rust type to construct.
    /// - `M`: value storage mode used by the provider.
    ///
    /// # Parameters
    /// - `input`: validated construction values.
    /// - `unchecked_visibility`: whether private field checks are bypassed.
    fn construct_inner<T, M>(
        self,
        input: ConstructionInputValue<M>,
        unchecked_visibility: bool,
    ) -> Result<T, ConstructionFailure<M>>
    where
        T: ValueFor<M>,
        M: ConstructionMode,
    {
        let target = &self.required_plan().target;
        let availability = self.required_plan().availability(unchecked_visibility);
        if let unavailable @ ConstructionAvailability::Unavailable { .. } = availability {
            return Err(ConstructionFailure::new(
                ConstructionError::Unavailable(unavailable),
                input,
            ));
        }
        let Some(provider) = self.required_plan().provider.for_mode::<M>() else {
            let error = ConstructionError::MissingProvider;
            return Err(ConstructionFailure::new(error, input));
        };

        let binding = match bind_input(self.required_plan(), &input, unchecked_visibility) {
            Ok(binding) => binding,
            Err(error) => return Err(ConstructionFailure::new(error, input)),
        };

        let values = take_bound_values(input, binding);
        let value = provider.construct(values);
        debug_assert_eq!(value.type_id(), target.identity().type_id);
        match value.downcast::<T>() {
            Ok(value) => Ok(value),
            Err(_) => panic!("construction provider returned a value with the wrong owner type"),
        }
    }

    /// Constructs a dynamically typed value from validated input.
    ///
    /// # Type Parameters
    /// - `M`: value storage mode used by the provider.
    /// - `I`: construction input representation.
    ///
    /// # Parameters
    /// - `input`: named, positional, or unit input values for the target.
    pub(crate) fn construct_dynamic<M, I>(self, input: I) -> Result<DynamicOwned<M>, ConstructionFailure<M>>
    where
        M: ConstructionMode,
        I: ConstructionInput<M>,
    {
        if self.target().kind == ConstructionTargetKind::Unsupported {
            return Err(ConstructionFailure::new(
                ConstructionError::WrongTargetKind,
                input.into_input(),
            ));
        }
        if self.plan.is_none() {
            return Err(ConstructionFailure::new(
                ConstructionError::Unavailable(self.availability()),
                input.into_input(),
            ));
        }
        self.construct_dynamic_inner(input.into_input(), false)
    }

    /// Constructs a dynamic value while bypassing reflected field visibility
    /// checks.
    ///
    /// # Safety
    /// The caller must uphold invariants protected by private or restricted
    /// fields.
    ///
    /// # Type Parameters
    /// - `M`: value storage mode used by the provider.
    /// - `I`: construction input representation.
    ///
    /// # Parameters
    /// - `input`: construction input values for the target.
    pub(crate) unsafe fn construct_dynamic_unchecked<M, I>(
        self,
        input: I,
    ) -> Result<DynamicOwned<M>, ConstructionFailure<M>>
    where
        M: ConstructionMode,
        I: ConstructionInput<M>,
    {
        if self.target().kind == ConstructionTargetKind::Unsupported {
            return Err(ConstructionFailure::new(
                ConstructionError::WrongTargetKind,
                input.into_input(),
            ));
        }
        if self.plan.is_none() {
            return Err(ConstructionFailure::new(
                ConstructionError::Unavailable(self.availability()),
                input.into_input(),
            ));
        }
        self.construct_dynamic_inner(input.into_input(), true)
    }

    /// Validates input and invokes the provider for a dynamic value.
    ///
    /// # Type Parameters
    /// - `M`: value storage mode used by the provider.
    ///
    /// # Parameters
    /// - `input`: validated construction values.
    /// - `unchecked_visibility`: whether private field checks are bypassed.
    fn construct_dynamic_inner<M: ConstructionMode>(
        self,
        input: ConstructionInputValue<M>,
        unchecked_visibility: bool,
    ) -> Result<DynamicOwned<M>, ConstructionFailure<M>> {
        if self.required_plan().target.kind == ConstructionTargetKind::Unsupported {
            return Err(ConstructionFailure::new(ConstructionError::WrongTargetKind, input));
        }
        let availability = self.required_plan().availability(unchecked_visibility);
        if let unavailable @ ConstructionAvailability::Unavailable { .. } = availability {
            return Err(ConstructionFailure::new(
                ConstructionError::Unavailable(unavailable),
                input,
            ));
        }
        let Some(provider) = self.required_plan().provider.for_mode::<M>() else {
            let error = ConstructionError::MissingProvider;
            return Err(ConstructionFailure::new(error, input));
        };
        let binding = match bind_input(self.required_plan(), &input, unchecked_visibility) {
            Ok(binding) => binding,
            Err(error) => return Err(ConstructionFailure::new(error, input)),
        };
        let value = provider.construct(take_bound_values(input, binding));
        if value.type_id() != self.required_plan().target.identity().type_id {
            panic!("construction provider returned a value with the wrong owner type");
        }
        Ok(value)
    }

    /// Updates a concrete struct from replacement field values.
    ///
    /// # Type Parameters
    /// - `T`: concrete Rust type to update.
    /// - `M`: value storage mode used by the provider.
    ///
    /// # Parameters
    /// - `input`: original value and requested field replacements.
    pub(crate) fn update<T, M>(self, input: UpdateInput<M>) -> Result<T, UpdateFailure<M>>
    where
        T: ValueFor<M>,
        M: ConstructionMode,
    {
        if self.target().kind != ConstructionTargetKind::Struct {
            return Err(UpdateFailure::new(UpdateError::WrongTargetKind, input));
        }
        if self.plan.is_none() {
            return Err(UpdateFailure::new(
                UpdateError::UpdateUnavailable(UpdateUnavailableReason::NoProvider),
                input,
            ));
        }
        let expected = self.required_plan().target.identity();
        let actual = T::identity();
        if expected.type_id != actual.type_id {
            return Err(UpdateFailure::new(
                UpdateError::TargetTypeMismatch(TypeMismatch::new(expected, actual)),
                input,
            ));
        }
        self.update_inner(input, false)
    }

    /// Updates an owned value while bypassing reflected field visibility
    /// checks.
    ///
    /// # Safety
    /// The caller must uphold invariants protected by private or restricted
    /// fields.
    ///
    /// # Type Parameters
    /// - `T`: concrete Rust type to update.
    /// - `M`: value storage mode used by the provider.
    ///
    /// # Parameters
    /// - `input`: original value and requested field replacements.
    pub(crate) unsafe fn update_unchecked<T, M>(self, input: UpdateInput<M>) -> Result<T, UpdateFailure<M>>
    where
        T: ValueFor<M>,
        M: ConstructionMode,
    {
        if self.target().kind != ConstructionTargetKind::Struct {
            return Err(UpdateFailure::new(UpdateError::WrongTargetKind, input));
        }
        if self.plan.is_none() {
            return Err(UpdateFailure::new(
                UpdateError::UpdateUnavailable(UpdateUnavailableReason::NoProvider),
                input,
            ));
        }
        let expected = self.required_plan().target.identity();
        let actual = T::identity();
        if expected.type_id != actual.type_id {
            return Err(UpdateFailure::new(
                UpdateError::TargetTypeMismatch(TypeMismatch::new(expected, actual)),
                input,
            ));
        }
        self.update_inner(input, true)
    }

    /// Validates replacements and invokes the provider for a concrete value.
    ///
    /// # Type Parameters
    /// - `T`: concrete Rust type to update.
    /// - `M`: value storage mode used by the provider.
    ///
    /// # Parameters
    /// - `input`: original value and requested field replacements.
    /// - `unchecked_visibility`: whether private field checks are bypassed.
    fn update_inner<T, M>(self, input: UpdateInput<M>, unchecked_visibility: bool) -> Result<T, UpdateFailure<M>>
    where
        T: ValueFor<M>,
        M: ConstructionMode,
    {
        let base_type = input.base.type_id();
        if base_type != self.required_plan().target.identity().type_id {
            let expected = self.required_plan().target.identity();
            let actual = input.base.ty().type_identity();
            return Err(UpdateFailure::new(
                UpdateError::BaseTypeMismatch(TypeMismatch::new(expected, actual)),
                input,
            ));
        }
        if self.required_plan().target.kind != ConstructionTargetKind::Struct {
            return Err(UpdateFailure::new(UpdateError::WrongTargetKind, input));
        }
        if let Some(reason) = self.required_plan().update_unavailable_reason() {
            return Err(UpdateFailure::new(UpdateError::UpdateUnavailable(reason), input));
        }
        let Some(provider) = self.required_plan().provider.for_mode::<M>() else {
            return Err(UpdateFailure::new(UpdateError::MissingProvider, input));
        };
        let binding = match bind_replacements(self.required_plan(), &input.replacements, unchecked_visibility) {
            Ok(binding) => binding,
            Err(error) => return Err(UpdateFailure::new(error, input)),
        };
        let UpdateInput { base, replacements } = input;
        let values = take_bound_values(replacements.into_input(), binding);
        let value = provider.update(base, values);
        if value.type_id() != self.required_plan().target.identity().type_id {
            panic!("update provider returned a value with the wrong owner type");
        }
        match value.downcast::<T>() {
            Ok(value) => Ok(value),
            Err(_) => panic!("update provider returned a value with the wrong owner type"),
        }
    }

    /// Updates a dynamically typed struct value.
    ///
    /// # Type Parameters
    /// - `M`: value storage mode used by the provider.
    ///
    /// # Parameters
    /// - `input`: original value and requested field replacements.
    pub(crate) fn update_dynamic<M: ConstructionMode>(
        self,
        input: UpdateInput<M>,
    ) -> Result<DynamicOwned<M>, UpdateFailure<M>> {
        if self.target().kind != ConstructionTargetKind::Struct {
            return Err(UpdateFailure::new(UpdateError::WrongTargetKind, input));
        }
        if self.plan.is_none() {
            return Err(UpdateFailure::new(
                UpdateError::UpdateUnavailable(UpdateUnavailableReason::NoProvider),
                input,
            ));
        }
        self.update_dynamic_inner(input, false)
    }

    /// Updates a dynamic value while bypassing reflected field visibility
    /// checks.
    ///
    /// # Safety
    /// The caller must uphold invariants protected by private or restricted
    /// fields.
    ///
    /// # Parameters
    /// - `input`: original value and requested field replacements.
    ///
    /// # Type Parameters
    /// - `M`: value storage mode used by the provider.
    pub(crate) unsafe fn update_dynamic_unchecked<M: ConstructionMode>(
        self,
        input: UpdateInput<M>,
    ) -> Result<DynamicOwned<M>, UpdateFailure<M>> {
        if self.target().kind != ConstructionTargetKind::Struct {
            return Err(UpdateFailure::new(UpdateError::WrongTargetKind, input));
        }
        if self.plan.is_none() {
            return Err(UpdateFailure::new(
                UpdateError::UpdateUnavailable(UpdateUnavailableReason::NoProvider),
                input,
            ));
        }
        self.update_dynamic_inner(input, true)
    }

    /// Validates replacements and invokes the provider for a dynamic value.
    ///
    /// # Type Parameters
    /// - `M`: value storage mode used by the provider.
    ///
    /// # Parameters
    /// - `input`: original value and requested field replacements.
    /// - `unchecked_visibility`: whether private field checks are bypassed.
    fn update_dynamic_inner<M: ConstructionMode>(
        self,
        input: UpdateInput<M>,
        unchecked_visibility: bool,
    ) -> Result<DynamicOwned<M>, UpdateFailure<M>> {
        if input.base.type_id() != self.required_plan().target.identity().type_id {
            return Err(UpdateFailure::new(
                UpdateError::BaseTypeMismatch(TypeMismatch::new(
                    self.required_plan().target.identity(),
                    input.base.ty().type_identity(),
                )),
                input,
            ));
        }
        if self.required_plan().target.kind != ConstructionTargetKind::Struct {
            return Err(UpdateFailure::new(UpdateError::WrongTargetKind, input));
        }
        if let Some(reason) = self.required_plan().update_unavailable_reason() {
            return Err(UpdateFailure::new(UpdateError::UpdateUnavailable(reason), input));
        }
        let Some(provider) = self.required_plan().provider.for_mode::<M>() else {
            return Err(UpdateFailure::new(UpdateError::MissingProvider, input));
        };
        let binding = match bind_replacements(self.required_plan(), &input.replacements, unchecked_visibility) {
            Ok(binding) => binding,
            Err(error) => return Err(UpdateFailure::new(error, input)),
        };
        let UpdateInput { base, replacements } = input;
        let value = provider.update(base, take_bound_values(replacements.into_input(), binding));
        if value.type_id() != self.required_plan().target.identity().type_id {
            panic!("update provider returned a value with the wrong owner type");
        }
        Ok(value)
    }
}

/// Binds construction input entries to the fields declared by a plan.
///
/// # Type Parameters
/// - `M`: value storage mode of the supplied values.
///
/// # Parameters
/// - `plan`: construction metadata describing the target fields.
/// - `input`: validated input values to bind.
/// - `unchecked_visibility`: whether field visibility checks are bypassed.
fn bind_input<M: ValueMode>(
    plan: &ConstructionPlan,
    input: &ConstructionInputValue<M>,
    unchecked_visibility: bool,
) -> Result<Binding, ConstructionError> {
    let shape = input.shape();
    if shape != plan.shape {
        return Err(ConstructionError::ShapeMismatch {
            expected: plan.shape,
            actual: shape,
        });
    }
    if let Some(field) = plan
        .fields
        .iter()
        .find(|field| matches!(field.policy, ConstructionFieldPolicy::Unavailable(_)))
        && let ConstructionFieldPolicy::Unavailable(reason) = field.policy
    {
        return Err(ConstructionError::FieldUnavailable {
            field: field.name,
            reason,
        });
    }
    let entries = input.entries();
    bind_entries(plan, &entries, unchecked_visibility, true)
}

/// Binds named update replacements to the fields declared by a plan.
///
/// # Type Parameters
/// - `M`: value storage mode of the supplied values.
///
/// # Parameters
/// - `plan`: construction metadata describing the target fields.
/// - `input`: named replacement values to bind.
/// - `unchecked_visibility`: whether field visibility checks are bypassed.
fn bind_replacements<M: ValueMode>(
    plan: &ConstructionPlan,
    input: &NamedFields<M>,
    unchecked_visibility: bool,
) -> Result<Binding, UpdateError> {
    let entries = input.entries();
    let binding = bind_named_entries(plan, &entries, unchecked_visibility, false).map_err(UpdateError::from)?;
    for (index, value) in binding.input_indices.iter().enumerate() {
        if value.is_some() {
            match plan.fields[index].update_policy {
                UpdateFieldPolicy::Replaceable => {}
                UpdateFieldPolicy::Preserved => {
                    return Err(UpdateError::FieldPreserved {
                        field: plan.fields[index].name,
                    });
                }
                UpdateFieldPolicy::Unavailable(reason) => {
                    return Err(UpdateError::FieldUpdateUnavailable {
                        field: plan.fields[index].name,
                        reason,
                    });
                }
            }
        }
    }
    Ok(binding)
}

/// Binds entries according to the input shape declared by the plan.
///
/// # Type Parameters
/// - `M`: value storage mode of the supplied values.
///
/// # Parameters
/// - `plan`: construction metadata describing the target fields.
/// - `entries`: input entries in their supplied order.
/// - `unchecked_visibility`: whether field visibility checks are bypassed.
/// - `check_required`: whether omitted required fields produce an error.
fn bind_entries<M: ValueMode>(
    plan: &ConstructionPlan,
    entries: &[InputEntryRef<'_, M>],
    unchecked_visibility: bool,
    check_required: bool,
) -> Result<Binding, ConstructionError> {
    if plan.shape == ConstructionShape::Positional {
        let mut binding = Binding {
            input_indices: vec![None; plan.fields.len()],
        };
        let mut position = 0;
        for (field_index, field) in plan.fields.iter().enumerate() {
            if matches!(field.policy, ConstructionFieldPolicy::ProviderOnly) {
                continue;
            }
            if let ConstructionFieldPolicy::Unavailable(reason) = field.policy {
                return Err(ConstructionError::FieldUnavailable {
                    field: field.name,
                    reason,
                });
            }
            if position == entries.len() {
                if matches!(field.policy, ConstructionFieldPolicy::Required) {
                    return Err(ConstructionError::MissingField { field: field.name });
                }
                continue;
            }
            let InputEntryRef::Positional(value) = &entries[position] else {
                unreachable!();
            };
            validate_value(field, value)?;
            validate_visibility(field, unchecked_visibility)?;
            binding.input_indices[field_index] = Some(position);
            position += 1;
        }
        if position != entries.len() {
            return Err(ConstructionError::TooManyValues {
                expected_max: position,
                actual: entries.len(),
            });
        }
        Ok(binding)
    } else {
        bind_named_entries(plan, entries, unchecked_visibility, check_required)
    }
}

/// Binds named input entries and validates their field policies.
///
/// # Type Parameters
/// - `M`: value storage mode of the supplied values.
///
/// # Parameters
/// - `plan`: construction metadata describing the target fields.
/// - `entries`: named input entries to bind.
/// - `unchecked_visibility`: whether field visibility checks are bypassed.
/// - `check_required`: whether omitted required fields produce an error.
fn bind_named_entries<M: ValueMode>(
    plan: &ConstructionPlan,
    entries: &[InputEntryRef<'_, M>],
    unchecked_visibility: bool,
    check_required: bool,
) -> Result<Binding, ConstructionError> {
    let mut binding = Binding {
        input_indices: vec![None; plan.fields.len()],
    };
    let mut seen = vec![false; plan.fields.len()];
    for (input_index, entry) in entries.iter().enumerate() {
        let InputEntryRef::Named { name, value } = entry else {
            return Err(ConstructionError::ShapeMismatch {
                expected: ConstructionShape::Named,
                actual: ConstructionShape::Positional,
            });
        };
        let Some((field_index, field)) = plan.fields.iter().enumerate().find(|(_, field)| field.name == *name) else {
            return Err(ConstructionError::UnknownField { field: (*name).into() });
        };
        if seen[field_index] {
            return Err(ConstructionError::DuplicateField { field: field.name });
        }
        seen[field_index] = true;
        if matches!(field.policy, ConstructionFieldPolicy::ProviderOnly) {
            return Err(ConstructionError::ProviderOnlyField { field: field.name });
        }
        if let ConstructionFieldPolicy::Unavailable(reason) = field.policy {
            return Err(ConstructionError::FieldUnavailable {
                field: field.name,
                reason,
            });
        }
        validate_visibility(field, unchecked_visibility)?;
        validate_value(field, value)?;
        binding.input_indices[field_index] = Some(input_index);
    }
    if check_required {
        for (index, field) in plan.fields.iter().enumerate() {
            if !seen[index] && matches!(field.policy, ConstructionFieldPolicy::Required) {
                return Err(ConstructionError::MissingField { field: field.name });
            }
        }
    }
    Ok(binding)
}

/// Checks that the caller may initialize the specified field.
///
/// # Parameters
/// - `field`: field metadata to check.
/// - `unchecked_visibility`: whether access checks are bypassed.
fn validate_visibility(field: &ConstructField, unchecked_visibility: bool) -> Result<(), ConstructionError> {
    if !unchecked_visibility && !field.visibility.is_public() {
        return Err(ConstructionError::FieldNotPublic { field: field.name });
    }
    Ok(())
}

/// Checks that a dynamic value has the field's registered Rust type.
///
/// # Type Parameters
/// - `M`: value storage mode of the supplied value.
///
/// # Parameters
/// - `field`: field metadata containing the expected type identity.
/// - `value`: dynamic value supplied for the field.
fn validate_value<M: ValueMode>(field: &ConstructField, value: &DynamicOwned<M>) -> Result<(), ConstructionError> {
    let field_identity = field.value_identity();
    if value.type_id() != field_identity.type_id {
        return Err(ConstructionError::ValueTypeMismatch {
            field: field.name,
            mismatch: TypeMismatch::new(field_identity, value.ty().type_identity()),
        });
    }
    Ok(())
}

/// Reorders validated input values into the provider's field declaration order.
///
/// # Type Parameters
/// - `M`: value storage mode of the supplied values.
///
/// # Parameters
/// - `input`: input values after validation.
/// - `binding`: mapping from plan fields to input positions.
fn take_bound_values<M: ValueMode>(input: ConstructionInputValue<M>, binding: Binding) -> Vec<Option<DynamicOwned<M>>> {
    let mut entries = input.into_entries();
    binding
        .input_indices
        .into_iter()
        .map(|index| index.map(|index| entries[index].take_value()))
        .collect()
}
