# 核心 API 契约

本文是 vNext 公开 API 的中文正式契约，与[英文版本](core_api_contract.md)对应。

## Context 所有权

`ReflectionContext::global()` 提供进程级视图。应用也可构建显式 context，选择 linked 声明和注册项。通过 `TypeDescriptor::of_in::<T>(&context)` 创建的描述符会保留该 context；从中取得的字段、方法、泛型定义和 capability 查询仍属于同一视图。静态声明信息可以复用，运行时索引和注册数据则属于各自 context。

## 查找与类型信息

`field()`、`method()` 等单项查询仅在恰好有一个匹配声明时成功。缺失和歧义会保留为结构化错误。集合访问和显式 `lookup_*` 方法按各自契约返回可选值或完整查找状态。

字段的 `type_expression()` 保留源码类型形状，包括泛型参数和包装类型。`find_concrete_type()` 返回字段所在 context 中的具体类型描述符。生成的元数据可以通过类型工厂提供描述符，即使该类型不在 context 的 `TypeId` 索引中；没有工厂时，该方法回退到索引查询。例如，只包含一个 `u32` 字段的反射 struct 即使位于空显式 context 中，也能得到属于该 context 的 `u32` 描述符，而 `context.find_type_by_id(TypeId::of::<u32>())` 返回 `None`。该描述符说明字段的具体类型，不代表 `u32` 已注册到 context。`find_concrete_type()` 会把索引查询错误视为不存在；`concrete_type()` 则将其保留为 `ReflectionError::Context`，并把未索引类型报告为结构化缺失类型错误。

`TypeId`、描述符地址和诊断 Rust 名称均为进程内标识。持久化或交换标识由应用负责。

## 构造与恢复

`TypeDescriptor::try_construction()` 和 `VariantDescriptor::try_construction()` 会区分 context 解析失败与有效 context 中没有匹配 provider。兼容入口 `construction()` 保留基于字段形状的回退，因而无法报告 context 解析错误；新的 checked 调用应处理 `try_construction()` 返回的 `Result`。便捷构造和更新会把 context 错误纳入结构化、非穷尽错误枚举，并在失败时保留拥有所有权的输入。`NamedFields::into_entries()` 按插入顺序移出命名值并保留重复名称；`UpdateInput::into_parts()` 返回原 base 与替换项，供调用方修正后重试。

## 全局 Context 状态

`ReflectionContext::global()` 返回进程级句柄。linked 注册数据会在首次使用时惰性聚合。其他线程等待当前构建；初始化线程的注册回调若递归访问 global，会 panic 而不是死锁。成功结果和返回的 `ContextError` 都会被缓存。回调 panic 会展开且不缓存结果，后续访问或等待线程可以重试。`is_initialized()` 表示初始化是否完成，不表示是否成功：显式 context 始终为 `true`；global 在成功或返回错误后变为 `true`。该状态契约由 [`src/runtime/tests/context.rs`](../src/runtime/tests/context.rs) 中的 `test_global_initialization_caches_success_and_failure_without_holding_its_lock`、`test_global_initialization_recursive_reentry_child`、`test_global_initialization_concurrent_callers_share_one_arc` 和 `test_global_initialization_waiter_restarts_after_initializer_panic` 见证。

## Checked 操作与恢复

typed 访问让 Rust 保留 owner 和 value 类型；dynamic 访问会检查精确运行时类型。更新失败会归还被拒绝的输入。adapter 执行前的调用失败会保留 receiver 和参数；用户代码开始执行后，反射无法撤销副作用。是否捕获 panic 由调用方策略决定。

`TypeMismatch::expected()` 和 `actual()` 返回 `std::any::TypeId`；`expected_name()` 和 `actual_name()` 返回诊断类型名，只供显示，不是稳定标识。

## Capability

Capability 查询通过 `CapabilitySpec` 同时约束 capability 类型和 adapter 契约。注册目标可以是具体类型或泛型定义，并使用类型化 adapter。名称或诊断字符串不能证明类型兼容。Capability 描述符暴露注册来源，并始终受查询 context 约束。

## 生成代码边界

支持分三个层级：

1. **应用 API：** 应用代码使用已文档化的公开描述符、context 和类型化注册 API。
2. **受限生成代码协议：** derive crate 和下游元数据生成器可在 runtime 与生成器版本协调时使用带版本的 `__private::codegen_v4` 协议。这属于协议调用，不是一般应用 API。支持的表达式符号见[架构协议章节](architecture.zh_CN.md#生成代码集成协议)，清单依据内置 derive 和已审查的 `rs-model-metadata`、`rs-model-metadata-mm-implementation` 消费方。
3. **其他实现细节：** 已记录协议清单以外的符号，包括其他 `__private` 和 `codegen_v4` 项，不承诺下游兼容性。

生成代码通过 `protocol::assert_protocol_version` 检查 `PROTOCOL_VERSION`，版本不匹配时编译失败。Runtime 与生成器必须协调版本。当前发布线继续提供已有 v4 协议符号。不兼容的协议变更需要新的版本化命名空间，并协调升级 runtime、derive 和受影响的下游生成器。

## 应用职责

Reflection 提供元数据和受检 adapter。解析、授权、业务校验、持久化、事务边界，以及被调用代码产生副作用后的补偿，仍由应用负责。

参见[架构](architecture.zh_CN.md)、[中文用户手册](user_guide.zh_CN.md)和[英文用户手册](user_guide.md)。
