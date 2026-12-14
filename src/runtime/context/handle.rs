// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================

use std::any::TypeId;
use std::sync::Arc;

use qubit_atomic::atomic::primitive::AtomicU64;

use crate::runtime::capability::capabilities::Capabilities;
use crate::runtime::capability::capability_target_id::CapabilityTargetId;
use crate::runtime::construct::ConstructionDescriptor;
use crate::runtime::context::collections::TraitDefinitions;
use crate::runtime::context::collections::Traits;
use crate::runtime::context::collections::TypeDefinitions;
use crate::runtime::context::collections::Types;
use crate::runtime::context::handle::registration::TraitObjectRegistration;
use crate::runtime::descriptor::TypeDescriptor;
use crate::runtime::descriptor::generic::TypeDefinitionDescriptor;
use crate::runtime::descriptor::generic::TypeDefinitionId;
use crate::runtime::descriptor::impl_descriptor::ImplDefinitionDescriptor;
use crate::runtime::descriptor::impl_descriptor::ImplDefinitionId;
use crate::runtime::descriptor::impl_descriptor::ImplDefinitions;
use crate::runtime::descriptor::impl_descriptor::ImplDescriptor;
use crate::runtime::descriptor::trait_descriptor::TraitCompleteness;
use crate::runtime::descriptor::trait_descriptor::TraitDefinitionDescriptor;
use crate::runtime::descriptor::trait_descriptor::TraitDefinitionId;
use crate::runtime::descriptor::trait_descriptor::TraitDefinitionMetadata;
use crate::runtime::descriptor::trait_descriptor::TraitDescriptor;
use crate::runtime::descriptor::type_kind::TypeKindMetadata;
use crate::runtime::error::ContextError;
use crate::runtime::error::LookupError;
use crate::runtime::error::LookupQuery;
use crate::runtime::error::LookupSubject;
use crate::runtime::identity::IntoLookupCandidate;
use crate::runtime::identity::ItemIdentity;
use crate::runtime::identity::ItemKind;
use crate::runtime::identity::LookupCandidate;
use crate::runtime::identity::StableItemId;
use crate::runtime::identity::TypeIdentity;
use crate::runtime::lookup::Lookup;

#[path = "builder.rs"]
pub(crate) mod builder;
#[path = "context_data.rs"]
pub(crate) mod data;
#[path = "global_context.rs"]
pub(crate) mod global;
#[path = "context_indexes.rs"]
pub(crate) mod indexes;
#[path = "registration.rs"]
pub(crate) mod registration;
use data::ContextData;
use global::GlobalContext;

static NEXT_CONTEXT_ID: AtomicU64 = AtomicU64::const_new(1);

/// Unique process-local identity of a reflection context instance.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ReflectionContextId(
    /// Monotonically allocated identifier for this process-local context.
    u64,
);

impl ReflectionContextId {
    /// Allocates the next unique process-local context identity.
    fn next() -> Self {
        Self(NEXT_CONTEXT_ID.relaxed().fetch_add(1))
    }
}

/// A context containing the registrations and indexes used for reflection
/// queries.
///
/// Explicit contexts keep registrations and descriptors isolated from the
/// process-wide context and from one another.
///
/// # Examples
///
/// ```
/// use qubit_reflect::ReflectionContext;
/// use qubit_reflect::TypeDescriptor;
/// use qubit_reflect::capability::{CapabilityRegistration, CapabilitySpec};
///
/// struct ExampleCapability;
///
/// impl CapabilitySpec for ExampleCapability {
///     type Adapter = &'static str;
///     const ID: &'static str = "example.context_label";
/// }
///
/// let populated = ReflectionContext::builder()
///     .include_type::<u32>()
///     .register(CapabilityRegistration::for_type::<u32, ExampleCapability>("populated"))
///     .build()
///     .expect("the populated context is valid");
/// let isolated = ReflectionContext::builder()
///     .include_type::<u32>()
///     .build()
///     .expect("the isolated context is valid");
///
/// let populated_type = TypeDescriptor::of_in::<u32>(&populated);
/// let isolated_type = TypeDescriptor::of_in::<u32>(&isolated);
/// assert!(std::ptr::eq(populated_type.context(), &populated));
/// assert!(std::ptr::eq(isolated_type.context(), &isolated));
/// assert_eq!(populated_type.capability::<ExampleCapability>().expect("lookup succeeds").adapter(), &"populated");
/// assert!(isolated_type.find_capability::<ExampleCapability>().expect("lookup succeeds").is_none());
/// ```
pub struct ReflectionContext {
    /// Unique identity allocated when the context handle is created.
    id: ReflectionContextId,
    /// Owned or process-wide state used to answer reflection queries.
    state: ContextState,
}

/// Context-bound description of one registered Rust trait-object type.
#[derive(Clone, Copy)]
pub struct TraitObjectDescriptor<'ctx> {
    /// Compiler-checked identity and source path for the registered object.
    registration: TraitObjectRegistration,
    /// Ties this descriptor to the context that resolved the registration.
    _context: std::marker::PhantomData<&'ctx ReflectionContext>,
}

/// Context-bound declaration facts for one marker-identified trait.
#[derive(Clone, Copy)]
pub struct RegisteredTraitDescriptor<'ctx> {
    /// Static declaration facts for the registered trait.
    metadata: &'static TraitDefinitionMetadata,
    /// Ties this descriptor to the context that owns the declaration.
    _context: std::marker::PhantomData<&'ctx ReflectionContext>,
}

impl RegisteredTraitDescriptor<'_> {
    /// Returns the source trait path retained by the registration.
    pub const fn path(self) -> &'static str {
        self.metadata.path
    }

    /// Returns the declared trait name retained by the registration.
    pub const fn name(self) -> &'static str {
        self.metadata.name
    }

    /// Returns whether complete source metadata is available.
    pub const fn completeness(self) -> TraitCompleteness {
        self.metadata.completeness
    }
}

impl TraitObjectDescriptor<'_> {
    /// Returns the source path supplied when the trait object was registered.
    pub const fn trait_path(self) -> &'static str {
        self.registration.trait_path()
    }

    /// Returns Rust's compiler-provided type name for the registered object.
    pub fn rust_type_name(self) -> &'static str {
        self.registration.rust_name()
    }
}

/// Storage backing a reflection context handle.
enum ContextState {
    /// Registrations owned by a separately created context.
    Explicit(
        /// Data and indexes owned by this explicit context.
        Arc<ContextData>,
    ),
    /// Registrations shared by the process-wide context.
    Global(
        /// Shared process-wide context state.
        &'static GlobalContext,
    ),
}

impl ReflectionContext {
    /// Looks up a registered trait declaration by its marker type identity.
    ///
    /// The marker identifies the declaration independently of its source
    /// path. A match returns declaration metadata, which may be incomplete
    /// when the trait is external. The marker type is not required to
    /// implement any trait.
    ///
    /// # Type Parameters
    ///
    /// * `D` — marker type identifying the registered trait definition.
    ///
    /// # Parameters
    ///
    /// * `self` — context queried for the marker registration.
    ///
    /// # Returns
    ///
    /// Returns `Some` when this context contains a declaration registered
    /// with `D` as its marker, or `None` when no declaration has that marker.
    ///
    /// # Errors
    ///
    /// Returns a [`ContextError`] if context data cannot be initialized or
    /// validated.
    ///
    /// # Panics
    ///
    /// When querying the global context, a panic from a linked registration
    /// callback is resumed. Recursive access to the global context from its
    /// own initialization callback also panics.
    ///
    /// # Examples
    ///
    /// ```
    /// use qubit_reflect::ReflectionContext;
    ///
    /// let context = ReflectionContext::builder().build()?;
    /// assert!(context.trait_definition_for::<u8>()?.is_none());
    /// # Ok::<(), qubit_reflect::error::ContextError>(())
    /// ```
    pub fn trait_definition_for<D: 'static>(&self) -> Result<Option<RegisteredTraitDescriptor<'_>>, ContextError> {
        Ok(self
            .data()?
            .trait_definition(TraitDefinitionId::of::<D>())
            .map(|metadata| RegisteredTraitDescriptor {
                metadata,
                _context: std::marker::PhantomData,
            }))
    }

    /// Looks up a uniquely registered incomplete external trait by source path.
    ///
    /// This lookup uses the retained source path, not a marker identity, and
    /// returns metadata only when the path identifies exactly one external
    /// incomplete trait definition.
    ///
    /// # Parameters
    ///
    /// * `path` — full source path of the external trait.
    ///
    /// # Returns
    ///
    /// Returns `Some` for a unique external incomplete definition at `path`.
    /// Returns `None` when no definition has that path, when multiple
    /// definitions share it, or when its unique definition is not marked
    /// `ExternalIncomplete`. These cases are not errors.
    ///
    /// # Errors
    ///
    /// Returns a [`ContextError`] if context data cannot be initialized or
    /// validated.
    ///
    /// # Panics
    ///
    /// When querying the global context, a panic from a linked registration
    /// callback is resumed. Recursive access to the global context from its
    /// own initialization callback also panics.
    ///
    /// # Examples
    ///
    /// ```
    /// use qubit_reflect::ReflectionContext;
    ///
    /// let context = ReflectionContext::builder().build()?;
    /// assert!(context.external_trait_definition("missing::Trait")?.is_none());
    /// # Ok::<(), qubit_reflect::error::ContextError>(())
    /// ```
    pub fn external_trait_definition(&self, path: &str) -> Result<Option<RegisteredTraitDescriptor<'_>>, ContextError> {
        Ok(self
            .external_trait_definition_by_path(path)?
            .map(|metadata| RegisteredTraitDescriptor {
                metadata,
                _context: std::marker::PhantomData,
            }))
    }

    /// Returns retained trait applications whose original source path matches
    /// exactly.
    ///
    /// Applications without a registered identity handle remain queryable and
    /// report [`TraitCompleteness::ExternalIncomplete`] through their
    /// descriptors.
    ///
    /// # Parameters
    ///
    /// * `path` — exact source path associated with the applications.
    pub fn trait_applications_by_path(&self, path: &str) -> Result<Box<[TraitDescriptor<'_>]>, ContextError> {
        Ok(self
            .data()?
            .trait_applications_by_path(path)
            .iter()
            .map(|metadata| TraitDescriptor::new(metadata, self))
            .collect())
    }

    /// Returns all registered concrete trait applications in registration
    /// order.
    pub fn trait_applications(&self) -> Result<Traits<'_>, ContextError> {
        let data = self.data()?;
        Ok(Traits::new(
            data.trait_applications_all()
                .iter()
                .map(|metadata| TraitDescriptor::new(metadata, self))
                .collect(),
        ))
    }

    /// Looks up a compiler-checked registered trait-object type.
    ///
    /// # Type Parameters
    ///
    /// * `T` — exact trait-object type whose registration is queried.
    ///
    /// # Parameters
    ///
    /// * `self` — context queried for the trait-object registration.
    pub fn trait_object<T: ?Sized + 'static>(&self) -> Result<Option<TraitObjectDescriptor<'_>>, ContextError> {
        Ok(self
            .data()?
            .trait_object(TypeId::of::<T>())
            .map(|registration| TraitObjectDescriptor {
                registration,
                _context: std::marker::PhantomData,
            }))
    }

    /// Returns a handle to the process-wide lazily initialized reflection
    /// context.
    ///
    /// The handle is available before its linked registration data is
    /// materialized. The first query or call to [`initialize`](Self::initialize)
    /// performs that work. Concurrent callers wait for the same build; a
    /// same-thread recursive query from a registration callback panics rather
    /// than deadlocking. A successful result and a returned `ContextError`
    /// are both cached for the process lifetime. If a registration callback
    /// panics, its unwind is not cached and a later call may retry.
    pub fn global() -> &'static Self {
        global::global_context()
    }

    #[cfg(test)]
    #[cfg(test)]
    pub(crate) fn empty() -> Self {
        Self::from_data(ContextData::empty())
    }

    /// Creates an explicit context from its already assembled registration
    /// data.
    ///
    /// # Parameters
    ///
    /// * `data` — owned registrations and indexes for the context.
    pub(crate) fn from_data(data: ContextData) -> Self {
        Self {
            id: ReflectionContextId::next(),
            state: ContextState::Explicit(Arc::new(data)),
        }
    }

    /// Creates a handle to the lazily initialized process-wide context.
    fn new_global() -> Self {
        static GLOBAL_STATE: std::sync::OnceLock<GlobalContext> = std::sync::OnceLock::new();
        Self {
            id: ReflectionContextId::next(),
            state: ContextState::Global(GLOBAL_STATE.get_or_init(GlobalContext::new)),
        }
    }

    /// Initializes the global context if needed and returns this context.
    ///
    /// Returns an error if linked registration materialization or validation
    /// fails.
    ///
    /// # Panics
    ///
    /// Panics with `recursive global reflection context initialization` if a
    /// registration callback recursively accesses the global context while it
    /// is being initialized.
    pub fn initialize(&self) -> Result<&Self, ContextError> {
        if let ContextState::Global(state) = &self.state {
            state.data()?;
        }
        Ok(self)
    }

    /// Reports whether registration initialization has completed.
    ///
    /// For an explicit context this is always `true`, because its data already
    /// exists. For the global context this becomes `true` after initialization
    /// completes, whether it returned data or a cached `ContextError`; it does
    /// not indicate that initialization succeeded. A callback panic leaves the
    /// global context uninitialized so a later access can retry.
    pub fn is_initialized(&self) -> bool {
        match &self.state {
            ContextState::Explicit(_) => true,
            ContextState::Global(state) => state.is_initialized(),
        }
    }

    /// Returns this context's unique process-local identity.
    pub fn id(&self) -> ReflectionContextId {
        self.id
    }

    /// Returns the materialized registration data for this context.
    pub(crate) fn data(&self) -> Result<Arc<ContextData>, ContextError> {
        match &self.state {
            ContextState::Explicit(data) => Ok(Arc::clone(data)),
            ContextState::Global(state) => state.data(),
        }
    }

    /// Finds a registered concrete type by its Rust `TypeId`.
    ///
    /// Returns `None` when the context has no registration for `id`.
    ///
    /// # Parameters
    ///
    /// * `id` — compiler identity of the requested concrete type.
    pub fn find_type_by_id(&self, id: TypeId) -> Result<Option<TypeDescriptor<'_>>, ContextError> {
        Ok(self
            .data()?
            .type_by_id(id)
            .map(|type_record| type_record.descriptor(self)))
    }

    /// Reports whether a concrete type with this compiler identity is
    /// registered.
    ///
    /// # Parameters
    ///
    /// * `id` — compiler identity of the concrete type.
    pub(crate) fn contains_type_id(&self, id: TypeId) -> Result<bool, ContextError> {
        Ok(self.data()?.contains_type_id(id))
    }

    /// Looks up concrete types by their full reflected name.
    ///
    /// # Parameters
    ///
    /// * `name` — full reflected Rust type name.
    pub fn lookup_type_by_name(&self, name: &str) -> Result<Lookup<TypeDescriptor<'_>>, ContextError> {
        let data = self.data()?;
        Ok(self.lookup_by_indexes(&data, data.indexes.types_by_name.get(name).map(Box::as_ref)))
    }

    /// Looks up concrete types by their final reflected name segment.
    ///
    /// # Parameters
    ///
    /// * `name` — final segment of the reflected Rust type name.
    pub fn lookup_type_by_short_name(&self, name: &str) -> Result<Lookup<TypeDescriptor<'_>>, ContextError> {
        let data = self.data()?;
        Ok(self.lookup_by_indexes(&data, data.indexes.types_by_short_name.get(name).map(Box::as_ref)))
    }

    /// Requires a registered concrete type with the given Rust `TypeId`.
    ///
    /// # Parameters
    ///
    /// * `id` — compiler identity of the requested concrete type.
    pub fn type_by_id(&self, id: TypeId) -> Result<TypeDescriptor<'_>, LookupError> {
        self.find_type_by_id(id)
            .map_err(LookupError::Context)?
            .ok_or(LookupError::Missing {
                subject: LookupSubject::Type,
                query: LookupQuery::TypeId(id),
            })
    }

    /// Requires exactly one concrete type with the given full reflected name.
    ///
    /// # Parameters
    ///
    /// * `name` — full reflected Rust type name.
    pub fn type_by_name(&self, name: &str) -> Result<TypeDescriptor<'_>, LookupError> {
        self.lookup_type_by_name(name)
            .map_err(LookupError::Context)?
            .into_unique(LookupSubject::Type, LookupQuery::Name(name.into()))
    }

    /// Requires exactly one concrete type with the given short name.
    ///
    /// # Parameters
    ///
    /// * `name` — final segment of the reflected Rust type name.
    pub fn type_by_short_name(&self, name: &str) -> Result<TypeDescriptor<'_>, LookupError> {
        self.lookup_type_by_short_name(name)
            .map_err(LookupError::Context)?
            .into_unique(LookupSubject::Type, LookupQuery::ShortName(name.into()))
    }

    /// Returns all registered concrete types in context order.
    ///
    /// # Panics
    ///
    /// Panics with `recursive global reflection context initialization` if a
    /// registration callback recursively accesses the global context while it
    /// is being initialized.
    pub fn types(&self) -> Result<Types<'_>, ContextError> {
        let data = self.data()?;
        Ok(Types::new(
            data.types
                .iter()
                .map(|type_record| type_record.descriptor(self))
                .collect(),
        ))
    }

    /// Returns all registered source type definitions in path order.
    pub fn type_definitions(&self) -> Result<TypeDefinitions<'_>, ContextError> {
        let data = self.data()?;
        Ok(TypeDefinitions::new(
            data.type_definitions()
                .into_iter()
                .map(|metadata| TypeDefinitionDescriptor::new(metadata, self))
                .collect(),
        ))
    }

    /// Looks up a source type definition by its full reflected path.
    ///
    /// # Parameters
    ///
    /// * `path` — full reflected path of the source definition.
    pub fn lookup_type_definition_by_name(
        &self,
        path: &str,
    ) -> Result<Lookup<TypeDefinitionDescriptor<'_>>, ContextError> {
        let data = self.data()?;
        let candidates = data
            .indexes
            .type_definitions_by_path
            .get(path)
            .into_iter()
            .flatten()
            .filter_map(|id| data.type_definition(*id))
            .map(|metadata| TypeDefinitionDescriptor::new(metadata, self))
            .collect::<Vec<_>>();
        Ok(match candidates.as_slice() {
            [] => Lookup::Missing,
            [only] => Lookup::Unique(*only),
            _ => Lookup::Ambiguous(candidates.into_boxed_slice()),
        })
    }

    /// Requires exactly one source type definition with the given full path.
    ///
    /// # Parameters
    ///
    /// * `path` — full reflected path of the source definition.
    pub fn type_definition_by_name(&self, path: &str) -> Result<TypeDefinitionDescriptor<'_>, LookupError> {
        self.lookup_type_definition_by_name(path)
            .map_err(LookupError::Context)?
            .into_unique(LookupSubject::TypeDefinition, LookupQuery::Name(path.into()))
    }

    /// Finds a source type definition by its opaque process-local identity.
    ///
    /// # Parameters
    ///
    /// * `id` — opaque process-local identity of the source definition.
    pub fn find_type_definition_by_id(
        &self,
        id: TypeDefinitionId,
    ) -> Result<Option<TypeDefinitionDescriptor<'_>>, ContextError> {
        self.type_definition(id)
    }

    /// Requires a source type definition with the given opaque identity.
    ///
    /// # Parameters
    ///
    /// * `id` — opaque process-local identity of the source definition.
    pub fn type_definition_by_id(&self, id: TypeDefinitionId) -> Result<TypeDefinitionDescriptor<'_>, LookupError> {
        self.find_type_definition_by_id(id)
            .map_err(LookupError::Context)?
            .ok_or_else(|| LookupError::Missing {
                subject: LookupSubject::TypeDefinition,
                query: LookupQuery::ItemId(StableItemId(format!("{id:?}").into())),
            })
    }

    /// Returns source type definitions whose final path segment matches `name`.
    ///
    /// # Parameters
    ///
    /// * `name` — final segment of the source definition path.
    pub fn type_definitions_by_short_name(&self, name: &str) -> Result<TypeDefinitions<'_>, ContextError> {
        let data = self.data()?;
        let definitions = data
            .indexes
            .type_definitions_by_short_name
            .get(name)
            .into_iter()
            .flatten()
            .filter_map(|id| data.type_definition(*id))
            .map(|metadata| TypeDefinitionDescriptor::new(metadata, self))
            .collect();
        Ok(TypeDefinitions::new(definitions))
    }

    /// Returns all registered source trait definitions in path order.
    pub fn trait_definitions(&self) -> Result<TraitDefinitions<'_>, ContextError> {
        let data = self.data()?;
        Ok(TraitDefinitions::new(
            data.trait_definitions()
                .into_iter()
                .map(|metadata| TraitDefinitionDescriptor::new(metadata, self))
                .collect(),
        ))
    }

    /// Returns all registered source implementation declarations in
    /// registration order.
    pub fn impl_definitions(&self) -> Result<ImplDefinitions<'_>, ContextError> {
        let definitions = self
            .data()?
            .impl_definitions()
            .iter()
            .map(|metadata| ImplDefinitionDescriptor::new(metadata, self))
            .collect();
        Ok(ImplDefinitions::new(definitions, self))
    }

    /// Looks up a source trait definition by its full reflected path.
    ///
    /// # Parameters
    ///
    /// * `path` — full reflected path of the source trait.
    pub fn lookup_trait_definition_by_name(
        &self,
        path: &str,
    ) -> Result<Lookup<TraitDefinitionDescriptor<'_>>, ContextError> {
        let data = self.data()?;
        let candidates = data
            .indexes
            .trait_definitions_by_path
            .get(path)
            .into_iter()
            .flatten()
            .filter_map(|id| data.trait_definition(*id))
            .map(|metadata| TraitDefinitionDescriptor::new(metadata, self))
            .collect::<Vec<_>>();
        Ok(match candidates.as_slice() {
            [] => Lookup::Missing,
            [only] => Lookup::Unique(*only),
            _ => Lookup::Ambiguous(candidates.into_boxed_slice()),
        })
    }

    /// Requires exactly one source trait definition with the given full path.
    ///
    /// # Parameters
    ///
    /// * `path` — full reflected path of the source trait.
    pub fn trait_definition_by_name(&self, path: &str) -> Result<TraitDefinitionDescriptor<'_>, LookupError> {
        self.lookup_trait_definition_by_name(path)
            .map_err(LookupError::Context)?
            .into_unique(LookupSubject::TraitDefinition, LookupQuery::Name(path.into()))
    }

    /// Returns source trait definitions whose final path segment matches
    /// `name`.
    ///
    /// # Parameters
    ///
    /// * `name` — final segment of the source trait path.
    pub fn trait_definitions_by_short_name(&self, name: &str) -> Result<TraitDefinitions<'_>, ContextError> {
        let data = self.data()?;
        let definitions = data
            .indexes
            .trait_definitions_by_short_name
            .get(name)
            .into_iter()
            .flatten()
            .filter_map(|id| data.trait_definition(*id))
            .map(|metadata| TraitDefinitionDescriptor::new(metadata, self))
            .collect();
        Ok(TraitDefinitions::new(definitions))
    }

    /// Resolves a candidate index list into a type lookup result.
    ///
    /// # Parameters
    ///
    /// * `data` — context data containing the indexed type records.
    /// * `indexes` — candidate type positions for the requested name.
    fn lookup_by_indexes(&self, data: &ContextData, indexes: Option<&[usize]>) -> Lookup<TypeDescriptor<'_>> {
        let Some(indexes) = indexes else {
            return Lookup::Missing;
        };
        let mut descriptors = indexes.iter().map(|index| data.types[*index].descriptor(self));
        let Some(first) = descriptors.next() else {
            return Lookup::Missing;
        };
        match descriptors.next() {
            None => Lookup::Unique(first),
            Some(second) => Lookup::Ambiguous(
                std::iter::once(first)
                    .chain(std::iter::once(second))
                    .chain(descriptors)
                    .collect(),
            ),
        }
    }

    #[cfg(test)]
    /// Returns the number of concrete types registered in the context.
    pub(crate) fn registered_type_count(&self) -> Result<usize, ContextError> {
        Ok(self.data()?.types.len())
    }

    /// Returns source shape metadata for a concrete type when available.
    ///
    /// # Parameters
    ///
    /// * `id` — compiler identity of the concrete type.
    pub(crate) fn shape_for(&self, id: TypeId) -> Result<Option<&'static TypeKindMetadata>, ContextError> {
        Ok(self.data()?.shape(id))
    }

    /// Returns effective methods registered for a concrete type.
    ///
    /// # Parameters
    ///
    /// * `id` — compiler identity of the target type.
    pub(crate) fn methods_for(
        &self,
        id: TypeId,
    ) -> Result<Arc<[crate::runtime::descriptor::method::ContextEffectiveMethod]>, ContextError> {
        Ok(self.data()?.methods(id))
    }

    /// Resolves a source type definition by its opaque identity.
    ///
    /// # Parameters
    ///
    /// * `id` — process-local identity of the source definition.
    pub(crate) fn type_definition(
        &self,
        id: TypeDefinitionId,
    ) -> Result<Option<TypeDefinitionDescriptor<'_>>, ContextError> {
        Ok(self
            .data()?
            .type_definition(id)
            .map(|metadata| TypeDefinitionDescriptor::new(metadata, self)))
    }

    /// Resolves incomplete external trait metadata by source path.
    ///
    /// # Parameters
    ///
    /// * `path` — full source path of the external trait.
    pub(crate) fn external_trait_definition_by_path(
        &self,
        path: &str,
    ) -> Result<Option<&'static TraitDefinitionMetadata>, ContextError> {
        Ok(self
            .data()?
            .trait_definition_by_path(path)
            .filter(|metadata| metadata.completeness == TraitCompleteness::ExternalIncomplete))
    }

    /// Returns capabilities registered for a concrete type identity.
    ///
    /// # Parameters
    ///
    /// * `type_id` — compiler identity of the target type.
    /// * `rust_name` — compiler type name used to form the target identity.
    pub(crate) fn capabilities_for_type(
        &self,
        type_id: TypeId,
        rust_name: &'static str,
    ) -> Result<Option<Arc<Capabilities>>, ContextError> {
        Ok(self
            .data()?
            .capabilities(&CapabilityTargetId::Type(TypeIdentity { type_id, rust_name })))
    }

    /// Returns capabilities registered for a generic definition.
    ///
    /// # Parameters
    ///
    /// * `definition` — process-local identity of the generic definition.
    pub(crate) fn capabilities_for_definition(
        &self,
        definition: TypeDefinitionId,
    ) -> Result<Option<Arc<Capabilities>>, ContextError> {
        Ok(self.data()?.capabilities(&CapabilityTargetId::Definition(definition)))
    }

    /// Returns concrete type registrations that instantiate a definition.
    ///
    /// # Parameters
    ///
    /// * `definition` — identity of the generic type definition.
    pub(crate) fn type_instances(
        &self,
        definition: TypeDefinitionId,
    ) -> Result<Box<[TypeDescriptor<'_>]>, ContextError> {
        let data = self.data()?;
        Ok(data
            .type_instances(definition)
            .iter()
            .filter_map(|type_id| data.type_by_id(*type_id))
            .map(|record| record.descriptor(self))
            .collect())
    }

    /// Returns concrete trait applications associated with a definition.
    ///
    /// # Parameters
    ///
    /// * `definition` — identity of the source trait definition.
    pub(crate) fn trait_applications_for_definition(
        &self,
        definition: TraitDefinitionId,
    ) -> Result<Box<[TraitDescriptor<'_>]>, ContextError> {
        let data = self.data()?;
        Ok(data
            .trait_applications(definition)
            .iter()
            .map(|metadata| TraitDescriptor::new(metadata, self))
            .collect())
    }

    /// Returns concrete impl applications associated with a definition.
    ///
    /// # Parameters
    ///
    /// * `definition` — identity of the source impl definition.
    pub(crate) fn impl_applications(
        &self,
        definition: ImplDefinitionId,
    ) -> Result<Box<[ImplDescriptor<'_>]>, ContextError> {
        let data = self.data()?;
        Ok(data
            .impl_applications(definition)
            .iter()
            .map(|metadata| ImplDescriptor::new(metadata, self))
            .collect())
    }

    /// Returns impl applications whose target type matches this identity.
    ///
    /// # Parameters
    ///
    /// * `target` — compiler identity of the target concrete type.
    pub(crate) fn impl_applications_for_target(
        &self,
        target: TypeId,
    ) -> Result<Box<[ImplDescriptor<'_>]>, ContextError> {
        let data = self.data()?;
        Ok(data
            .impl_applications_for_target(target)
            .iter()
            .map(|metadata| ImplDescriptor::new(metadata, self))
            .collect())
    }

    /// Returns construction plans registered for a concrete target type.
    ///
    /// # Parameters
    ///
    /// * `target` — compiler identity of the concrete target type.
    pub(crate) fn construction_plans(&self, target: TypeId) -> Result<Box<[ConstructionDescriptor<'_>]>, ContextError> {
        let data = self.data()?;
        Ok(data
            .construction_plans(target)
            .iter()
            .map(|plan| ConstructionDescriptor::new(plan))
            .collect())
    }
}

impl IntoLookupCandidate for TypeDescriptor<'_> {
    /// Converts the descriptor identity into its lookup index candidate.
    fn into_lookup_candidate(self) -> LookupCandidate {
        let identity = self.type_identity();
        let display_name: Box<str> = identity.rust_name.into();
        LookupCandidate {
            identity: ItemIdentity {
                kind: ItemKind::Type,
                stable_id: StableItemId(display_name.clone()),
                display_name: display_name.clone(),
            },
            display_name,
            origin: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ReflectionContext;
    use crate::runtime::context::handle::registration::Registration;
    use crate::runtime::context::handle::registration::TraitObjectRegistration;
    use crate::runtime::descriptor::generic::GenericDefinitionMetadata;
    use crate::runtime::descriptor::trait_descriptor::TraitCompleteness;
    use crate::runtime::descriptor::trait_descriptor::TraitDefinitionMetadata;
    use crate::runtime::descriptor::trait_descriptor::Visibility;
    use crate::runtime::error::LookupError;
    use crate::runtime::error::LookupSubject;
    use crate::runtime::lookup::Lookup;

    struct Marker;

    static NO_GENERICS: GenericDefinitionMetadata = GenericDefinitionMetadata::new(&[], &[]);
    static TRAIT_DEFINITION: TraitDefinitionMetadata = TraitDefinitionMetadata::new::<Marker>(
        "DisplayLike",
        "tests::DisplayLike",
        Visibility::Public,
        TraitCompleteness::Complete,
        &NO_GENERICS,
        &[],
        &[],
        &[],
        &[],
    );

    #[test]
    fn test_empty_context_lookups_return_precise_missing_results_and_remain_usable() {
        let context = ReflectionContext::empty();

        assert!(
            context
                .find_type_by_id(std::any::TypeId::of::<u8>())
                .expect("empty context lookup succeeds")
                .is_none()
        );
        assert!(matches!(
            context.lookup_type_by_name("missing::Type").unwrap(),
            Lookup::Missing
        ));
        assert!(matches!(
            context.lookup_type_by_short_name("Missing").unwrap(),
            Lookup::Missing
        ));
        assert!(matches!(
            context.lookup_type_definition_by_name("missing::Definition").unwrap(),
            Lookup::Missing
        ));
        assert!(
            context
                .trait_definition_for::<Marker>()
                .expect("typed trait lookup succeeds")
                .is_none()
        );
        assert!(
            context
                .external_trait_definition("external::Trait")
                .expect("external trait lookup succeeds")
                .is_none()
        );
        assert!(
            context
                .trait_object::<dyn std::fmt::Debug>()
                .expect("trait object lookup succeeds")
                .is_none()
        );
        assert!(matches!(
            context.type_by_id(std::any::TypeId::of::<u8>()),
            Err(LookupError::Missing {
                subject: LookupSubject::Type,
                ..
            })
        ));
        assert!(std::ptr::eq(
            context.initialize().expect("explicit context initializes"),
            &context
        ));
        assert!(context.is_initialized());
    }

    #[test]
    fn test_strict_lookup_failure_does_not_prevent_later_successful_lookup() {
        struct Registered;
        impl crate::runtime::descriptor::Reflect for Registered {
            fn __reflect_registration() -> &'static crate::runtime::descriptor::TypeRegistration<Self> {
                static REGISTRATION: crate::runtime::descriptor::TypeRegistration<Registered> =
                    crate::runtime::descriptor::TypeRegistration::new();
                &REGISTRATION
            }
        }

        let context = ReflectionContext::builder()
            .include_type::<Registered>()
            .build()
            .expect("fixture context builds");
        assert!(matches!(
            context.type_by_name("missing::Type"),
            Err(LookupError::Missing {
                subject: LookupSubject::Type,
                ..
            })
        ));
        let recovered = context
            .type_by_id(std::any::TypeId::of::<Registered>())
            .expect("a failed lookup leaves the context available");
        assert_eq!(recovered.type_id(), std::any::TypeId::of::<Registered>());
    }

    #[test]
    fn test_registered_trait_handle_getters_preserve_metadata_and_object_path() {
        let context = ReflectionContext::builder()
            .register(
                Registration::metadata_only()
                    .with_trait_definition(&TRAIT_DEFINITION)
                    .with_trait_object(TraitObjectRegistration::of::<dyn std::fmt::Display>(
                        "std::fmt::Display",
                    )),
            )
            .build()
            .expect("trait metadata context builds");

        let definition = context
            .trait_definition_for::<Marker>()
            .expect("trait marker lookup succeeds")
            .expect("trait definition is registered");
        assert_eq!(definition.path(), "tests::DisplayLike");
        assert_eq!(definition.name(), "DisplayLike");
        assert_eq!(definition.completeness(), TraitCompleteness::Complete);

        let object = context
            .trait_object::<dyn std::fmt::Display>()
            .expect("trait object lookup succeeds")
            .expect("object registration is present");
        assert_eq!(object.trait_path(), "std::fmt::Display");
        assert_eq!(object.rust_type_name(), std::any::type_name::<dyn std::fmt::Display>());
    }
}
