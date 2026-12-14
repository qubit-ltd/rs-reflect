# Core API Contract

This document is the normative English contract for the vNext public API. Its Chinese counterpart is [核心 API 契约](core_api_contract.zh_CN.md).

## Context ownership

`ReflectionContext::global()` provides the process-wide view. Applications can build explicit contexts to select linked declarations and registrations. A descriptor created with `TypeDescriptor::of_in::<T>(&context)` retains that context; fields, methods, generic definitions, and capability queries reached from it stay bound to the same view. Static declaration facts can be reused, while runtime indexes and registrations belong to their context.

## Lookup and type information

Singular lookup such as `field()` and `method()` succeeds only when exactly one matching declaration exists. Missing and ambiguous results remain structured errors. Collection access and explicit `lookup_*` methods provide optional or complete lookup states where appropriate.

A field's `type_expression()` preserves the source-level type shape, including generic parameters and wrappers. `find_concrete_type()` returns the concrete descriptor in the field's context. Generated metadata can supply a descriptor through a type factory even when that type is absent from the context's `TypeId` index; otherwise the method falls back to that index. For example, a reflected struct containing only a `u32` field can produce a `u32` descriptor in an empty explicit context, while `context.find_type_by_id(TypeId::of::<u32>())` returns `None`. This result describes the field type but does not register `u32` in the context. `find_concrete_type()` maps context lookup errors to absence; `concrete_type()` preserves them as `ReflectionError::Context` and reports an unindexed type as a structured missing-type lookup error.

`TypeId`, descriptor addresses, and diagnostic Rust names are process-local identities. Persisted or exchanged identifiers are the application's responsibility.

## Checked operations and recovery

Typed access keeps owner and value types visible to Rust. Dynamic access checks exact runtime types. Failed updates return the rejected input with the error. Invocation failures before adapter execution retain receivers and arguments; once user code begins, reflection cannot roll back side effects. Panic handling is an explicit caller policy.

`TypeMismatch::expected()` and `actual()` return `std::any::TypeId`; `expected_name()` and `actual_name()` return diagnostic type names. The names are for display and are not stable identities.

Explicit contexts aggregate selected types and selected binding targets; malformed linked capabilities and conflicting registrations fail context construction.

## Construction and recovery

`TypeDescriptor::try_construction()` and `VariantDescriptor::try_construction()` distinguish context resolution failures from a valid context with no matching provider. The compatibility `construction()` entry point retains its shape-based fallback and therefore cannot report context-resolution errors; new checked callers should handle the `Result` from `try_construction()`. Convenience construct and update operations return context failures in their structured, non-exhaustive error enums and retain the owned input for recovery. `NamedFields::into_entries()` moves out named values in insertion order, preserving duplicate names, and `UpdateInput::into_parts()` returns the original base and replacements so callers can correct and retry.

## Global context state

`ReflectionContext::global()` returns the process-wide handle. Its linked registration data is aggregated lazily on first use. Other threads wait for the active build; recursive access from the initializing thread panics instead of deadlocking. Successful results and returned `ContextError`s are cached. A panic unwinds without caching a result, so a later access or waiting thread retries initialization. `is_initialized()` reports completion, not success: it is always true for explicit contexts and becomes true for the global context after either success or a returned error. The state contract is witnessed by [`src/runtime/tests/context.rs`](../src/runtime/tests/context.rs), including `test_global_initialization_caches_success_and_failure_without_holding_its_lock`, `test_global_initialization_recursive_reentry_child`, `test_global_initialization_concurrent_callers_share_one_arc`, and `test_global_initialization_waiter_restarts_after_initializer_panic`.

## Capabilities

Capability queries specify both a capability type and its adapter contract through `CapabilitySpec`. Registrations target concrete types or generic definitions with typed adapters. A name or diagnostic string does not establish compatibility. Capability descriptors expose registration origin and remain scoped to the querying context.

## Generated-code boundary

There are three distinct support tiers:

1. **Application API:** application code should use the documented public descriptors, contexts, and typed registration APIs.
2. **Restricted generated-code protocol:** derive crates and downstream metadata generators may consume the versioned `__private::codegen_v4` protocol when they coordinate runtime and generator versions. This is protocol use, not ordinary application API use. Its supported expression symbols are limited to the inventory in [the architecture protocol section](architecture.md#generated-code-integration-protocol); that inventory reflects the built-in derive and audited consumers in `rs-model-metadata` and `rs-model-metadata-mm-implementation`.
3. **Other implementation details:** symbols outside the documented protocol inventory, including other `__private` and `codegen_v4` items, have no downstream compatibility promise.

Generated code checks `PROTOCOL_VERSION` with `protocol::assert_protocol_version`; a mismatch fails compilation. Keep the runtime and generator versions coordinated. Existing v4 protocol symbols remain available throughout the current release line. An incompatible protocol change requires a new versioned namespace and a coordinated upgrade of the runtime, derive crate, and affected downstream generators.

## Application responsibilities

Reflection supplies metadata and checked adapters. Applications remain responsible for parsing, authorization, business validation, persistence, transaction boundaries, and compensation for effects produced by called code.

See the [architecture](architecture.md), [English user guide](user_guide.md), and [中文用户手册](user_guide.zh_CN.md).
