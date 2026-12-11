---
title: 范围与限制
description: cc-uax 的支持范围、拒绝策略和当前具名缺口。
---

# 范围与限制

序列化判断对照 UE4.0–5.9 源码核对。接受窗口是 `FileVersionUE4` 214–522（UE4 格式的包）和 `FileVersionUE5` 1000–1018（UE5 格式的包）。两端都在 `PackageFileSummary::parse` 里按超出范围拒绝，而不是事后推断。

## 支持范围内

有版本信息、未 Cook 的 UE4.0–5.9 编辑器包：UE4 格式的包（`FileVersionUE5` = 0）的 `FileVersionUE4` 为 214–522，UE5 格式的包的 `FileVersionUE5` 为 1000–1018。证据完整时可以为 `status=complete`。

真实项目已经覆盖过 `FileVersionUE4` 397、451、482、490、504、514、517、518、521 和 522，以及 `FileVersionUE5` 1002–1004、1006–1009 和 1012–1018。其余版本尚未在真实资产中见到：它们按对照源码核对过的版本门控解码，但还没有真实包加以确认。

文件版本不等于发行版：5.7–5.9 都写 `1018`，5.2 和 5.3 都写 `1009`。因此项目报告还会按保存包的引擎发行版统计包数（`analysis.engine_releases`）。在参考项目中，5.0 到 5.8 的每个发行版以及大部分 4.x 发行版都保存过真实的包，但 5.2（18 个包）、5.4（1 个）和 5.8（22 个）覆盖很少，这几个发行版上的证据验证得较少。另有一份 UE5.9 项目覆盖了 8 个由 5.9 保存的包，但都未携带打包偏移；该布局由按 UE 源码构造的测试样本覆盖。

## 超出范围

会被拒绝而不是猜着解析：

- UE3 及更早，以及 `FileVersionUE4` 低于 214 的 UE4 格式包
- 高于 `FileVersionUE4` 522 或 `FileVersionUE5` 1018（本解析器未见过的布局）
- cooked 包，包括带 `PKG_Cooked` 或 `PKG_UnversionedProperties` 标志的包
- 无版本包
- 大端以及包级压缩

`cc-uax asset` 对超范围包以退出码 `1` 输出 error 文档。`cc-uax project` 把它记为 `unsupported` 证据，进程仍以 `0` 退出（见 [CLI](./cli.md) 与[报告](./reports.md)）。

UE4 格式的包（`FileVersionUE5` = 0，`FileVersionUE4` 为 214–522）不是 unsupported：它与 UE5 格式的包由同一批解码器接受并分析，并带有 `file_version_ue4` 而不是 `file_version_ue5`。

## 当前限制

- RigVM 编译字节码（`rig_vm_bytecode`）、压缩 RigHierarchy（`rig_hierarchy`）的源码级还原
- 编译后的 Niagara VM/GPU payload（`niagara_compiled`，具名 capability，不是匿名尾巴）
- 旧版（低于 1012）属性 tag 中的 set/map 元素 struct：tag 不记录 struct 名，除非该属性的声明已知：来自包自身的生成类（其类在同一个包内的实例上的 Blueprint 变量），或来自 cc-uax 携带的引擎声明（限定在声明它们的类型内）。类位于其他包的实例、由 `UserDefinedStruct` 声明的 struct（其字段不会被解码），以及 cc-uax 未列出的原生所有者，仍保持 opaque
- 布局依赖 UE 反射或类注册表的 payload
- 无法由序列化图、属性、配置或引用证明的运行时行为
- 尚未内置 `cc-uax` 专用解码器的引擎或插件原生序列化 struct（`TStructOpsTypeTraits` 声明 `WithSerializer` / `WithStructuredSerializer`，或在 `≥1012` tag 上带原生标志）；其 payload 会报告为 `@opaque: "native_serializer_undecoded"`（`type` 指明 struct 名）并附带 `native_struct_undecoded` 警告，因此项目报告的 opaque 分组会直接列出缺少哪些原生 struct
- 项目自定义的 `UBlueprintGeneratedClass` 子类的 sparse class data：只识别依据 UE 源码生成的引擎和插件子类，因此项目自己 C++ 中定义的类，其 CDO 尾部仍是 class payload
- macro closure 止步于所提供 mount 之外的库：定义在未挂载包中的 macro（例如未挂载 `EditorBlueprintResources` 时的引擎标准 macro）会让 closure 保持不完整，而不是被猜测
- 原生 C++ 类默认值不在资产里：对没有任何已索引 Blueprint 类声明的属性，`focused_defaults` 报告 `native_default_unknown`；对 Blueprint 声明但其 CDO 省略的属性，则报告 `declared_default_omitted`，且不会生成取值
- 单个超大资产的内存：tagged 数据达到数百 MB 的包（Chaos 缓存、长动画序列）会解码成数倍于其大小的值树。项目扫描同一时间最多只在内存中保留两个这样的包，但对这类资产执行 `cc-uax asset --view full`（尤其是加 `--max-output-bytes` 时）可能需要数 GB 内存

编译后的 Blueprint 字节码已经不在这个清单里：`UStruct`、`UFunction` 和 `UClass` 按结构化字段解码，Kismet 指令流也会反汇编，因此 Blueprint 的函数、变量以及编译代码触及的目标都是可报告的证据。linker 表仍然装不下的，是以字符串形式填进图 pin 的资源路径，`reference_evidence` 会按资产逐个度量这部分残差，而不是留一句没有边界的免责声明。

证据不完整时，下游结论必须保留 `partial`、`unsupported`、diagnostics 和 capability 限制。

同一个 `FileVersionUE5`（或两个发行版之间的 `FileVersionUE4`）不保证同一种布局：UE5.7–5.9 共享 `1018`，但布局仍有区别。UE5.9 冻结了这个版本号，并可能把可选表的偏移编码进 `LegacyFileVersion`。cc-uax 还原该字段后，仍使用包头声明的表偏移。其他布局差异由 custom version 和必要时的引擎版本来区分。

## 资源边界

分析前会验证包表中的名称和对象索引、outer 链，以及非空 export 的字节范围。索引无效、outer 循环或 export 载荷重叠属于格式错误，不是版本不支持。反射声明的 `ArrayDim` 必须为正数。

- 旧式 `UProperty` 重建每个包最多展开 65,536 个字段。预算耗尽产生 `uproperty_expansion_limit`；inner 引用循环或嵌套超过 32 层产生 `uproperty_inner_unresolved`。
- RigVM 重建每个包最多展开 65,536 个节点、pin 和 injection。预算耗尽产生 `rigvm_expansion_limit`；pin 循环或深度达到 128 产生 `rigvm_pin_hierarchy_cycle`。这个计数器不覆盖 link 和其他所有图集合。
- 聚焦默认字段枚举另有 65,536 条查询预算，由请求的所有类共享。无效维度或预算耗尽会成为 `stage=focus` failure；仍保留报告，strict 模式退出 `2`，`--allow-partial` 退出 `0`。

这些上限只约束特定展开路径，不是全局内存上限；`--max-output-bytes` 只在分析之后起作用。大型有效值树仍可能需要大量内存。

## 验证

序列化判断对照 UE4.0–5.9 源码核对，并用外部真实编辑器资产验证。真实语料的验收门禁由独立于 workspace crate 维护的 harness 定义，它不作为 workspace 成员提交，也独立于普通 workspace 测试。外部资产和机器相关路径保留在本地，仓库不提交它们。

## 许可

[MIT](https://github.com/cyber-tao/cc-uax/blob/master/LICENSE)
