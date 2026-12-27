---
title: 报告
description: 如何阅读 cc-uax 的资产报告和项目报告，不要把缺口当成成功。
---

# 报告

解析层内部使用强类型结果，只在 CLI 边界渲染 JSON。资产报告直接包含 `coverage`、`capabilities` 和 `diagnostics`；项目报告通过聚合 `analysis`、inventory 中的紧凑分析、生成的 `reachability` 以及可选的完整 `focused` 分析提供同类证据。

字段级契约是 [`report-contract.md`](https://github.com/cyber-tao/cc-uax/blob/master/skills/cc-uax/references/report-contract.md)。本页是阅读指南，不重复每一个字段。

## 状态

| 状态 | 含义 |
|---|---|
| `complete` | 当前 view 所要求的证据全部解码，且没有未解决缺口。 |
| `partial` | 报告仍可用，但至少一个请求区域失败、保持 opaque 或无法连接。 |
| `unsupported` | 当前包/版本无法提供请求的能力。 |

`known_opaque` 是明确的能力结果，不等于成功。典型例子包括尚不能表示为源码级逻辑的 RigVM 编译字节码和压缩 RigHierarchy（见[范围与限制](./limits.md)）。只要请求的能力存在此类缺口，报告就不能升级为 `complete`。

对项目报告而言，当存在任何 `failures` 条目、任何 `--focus` 问题，或任何 `cache` 阶段之外的扫描 `diagnostics`（例如跳过的符号链接、由多个 `.uproject` 共享的 `Content` 树、无法列出的目录）时，顶层 `status` 会是 `partial`。聚合的 `analysis.status` 同时考虑已索引资产和扫描失败，但不计扫描 diagnostics 或随后的 focus failure，因此报告可能同时出现顶层 `status=partial` 与 `analysis.status=complete`——阅读 `diagnostics` 和 `failures` 即可看到原因。

空的 diagnostics 数组本身不能证明完整性。要把 `status`、`coverage`、字节消耗和 `capabilities` 放在一起看。

## 资产报告（缩略）

```jsonc
{
  "schema_version": /* see report-contract.md */,
  "view": "full",
  "status": "complete",
  "summary": { /* 包名、文件版本与 custom version、引擎版本、各表计数 */ },
  "references": { /* assets、scripts、soft、editor_only */ },
  "reference_evidence": { /* 仅 full view 出现：将解码出的值与引用表交叉核对 */ },
  "imports": [ /* … */ ],
  "exports": [ /* 带标签属性、metadata、source_files、member、script（有序字节码 `operations` 仅在 full view 出现）、sparse_class_data、redirector_destination、serialization */ ],
  "graphs": [ /* K2/EdGraph；另有 rigvm_graphs、pcg_graphs、state_tree_graphs */ ],
  "blueprint_semantics": { /* logic 与 full view：macro、Timeline、曲线、动画节点、变量；记录指向 export */ },
  "coverage": {
    /* 非零的请求/已解码/opaque/失败计数 */
  },
  "diagnostics": [ /* … */ ],
  "capabilities": [ /* 各能力的证据与限制 */ ],
  "known_opaque": [ /* 逐区域字节范围与原因 */ ]
}
```

报告会省略部分空集合和零计数。请先检查当前视图和 `@elided` 标记。属性值可能显式保存 `false`、`0` 或 `null`，不能仅根据缺失字段推断默认值。

## 项目报告（缩略）

```jsonc
{
  "schema_version": /* see report-contract.md */,
  "status": "complete",
  "layout": {},
  "mounts": [],
  "entry_points": {},
  "reachability": { /* 配置根、可达包、closure 成员和缺口 */ },
  "analysis": { /* 聚合 status、资产计数、汇总 coverage、capability 直方图与 FileVersionUE5、FileVersionUE4 与引擎发行版分布 */ },
  "stats": { /* 全部文件系统/索引/缓存计数，含零值 */ },
  "inventory": [ /* 每个包一条紧凑的逐资产分析摘要 */ ],
  "forward": { /* linker 表记录的出边邻接 */ },
  "reverse": { /* linker 表记录的入边邻接 */ },
  "value_references": { /* 从解码属性、pin 与字节码提取的仅值级边 */ },
  "editor_only_references": { /* UE 记录为非游戏内使用的 forward 边 */ },
  "ownership_closure": { /* World Partition 与已解码 Level Instance / PLA 归属闭包 */ },
  "dependency_resolutions": [ /* 重定向链、缺失或不可用的包、环、未序列化的对象 */ ],
  "focused_defaults": { /* 每个 focus 的 Blueprint 类：各默认值来自哪里 */ },
  "macro_closures": { /* 每个调用了 macro 的 focus Blueprint：它所到达的已保存 macro 主体 */ },
  "failures": [ /* … */ ],
  "diagnostics": [ /* … */ ],
  "focused": { /* 匹配 --focus 的完整 AssetAnalysis */ }
}
```

## 身份

用包路径加上适配器与图/模型身份作为命名空间。显示名只是标签。

- `diagnostics[]` 和 `known_opaque[]` 中指向 export 的每条 `path` 均为 `/exports/<index>/...`，其中 `<index>` 是 1-based 的包内索引（`exports[].index`），不是从 0 开始的数组下标。
- K2/EdGraph 的边是 `kind=exec|data`。图内连通性由 `edges` 承载。pin 的 `linked_to` 只保留跨图或未解析的连接。以独立 `UEdGraphPin_Deprecated` 对象存储的 pin（UE4.0–4.12，早于 `EdGraphPinOptimized`）没有 GUID，在 `pin_id` 和边中标识为 `export:<N>`。
- RigVM 的 link 同时保存源/目标 pin 路径。不要把编辑器镜像图再算一遍。
- StateTree 和 PCG 节点带有提炼字段和稳定 `index`。完整带标签属性在对应 `exports[]` 项上。

### 包归属与保存值

导入对象的 Outer 路径可以指向关卡，而对象实际保存在外部包中。依赖边和 `editor_only` 优先采用导入链上第一个显式 `PackageName`，缺失时再使用最外层的包导入行。UE5.8 起，过滤编辑器数据的包可能用 `ObjectName` 占位，这个值不代表包名。StateTree 的 `editor_data_index` 为负数时指向导入对象，不能据此计入本包状态。

UE5.3 会为已设值的 Optional 保存内层属性标签，UE5.4 起直接保存值。可覆盖的 Map 可以保存整表替换值。若差量依赖缺失的默认值，报告会保留未解码证据，不能据此推断 Map 为空。

UE5.2 和 UE5.3 都写入文件版本 1009。解析器依据保存版本判断 `Gender` 格式参数是否携带实际值。旧包只保存类型时，报告显示 `{"type":"Gender","value_serialized":false}`。无法确定布局时，报告会保留未解码证据。文本生成器的非空自定义载荷也会标为未解码，包括引脚中的文本。

## 派生的 Blueprint 证据

- **语义记录指向导出项。** 对于 `blueprint_semantics`，先查找满足 `exports[].index == evidence.export_index` 的项，再沿 `evidence.property_path` 读取其 `properties`。编号从 1 开始，不要直接用作数组下标。若条目或属性被省略，请补查后再引用。
- **`sparse_class_data`** 的存储状态有 `absent`、`empty`、`serialized` 和 `not_serialized`。`not_serialized` 表示保存了指针但没有载荷（UE 只在某个仅编辑器标志被设置时才写载荷），这是完整证据，不是缺口。
- **`focused_defaults`** 区分显式保存值 `explicit_serialized`、父类继承值 `inherited_parent_cdo`、声明后省略 `declared_default_omitted`、原生默认值未知 `native_default_unknown` 和未解析 `unresolved`。声明后省略时，只有 `unresolved_reason=omitted_equals_type_default` 才能推断类型空值。`struct_value_missing` 和 `declared_not_serialized` 都要保留原因，取值未知。
- **`dependency_resolutions`** 只列出值得阅读的引用，每条带 `resolution` 状态：`missing_package`、`package_unavailable`、`object_not_serialized`、`redirect_cycle`、`redirect_destination_undecoded`、`null_redirect_destination`、`invalid_reference`、重定向后超出挂载范围的 `outside_indexed_mounts`，或经重定向链得到的 `resolved`。`object_not_serialized` 只说明已保存的 export 表里没有该对象；构造函数或 PostLoad 可能在运行时创建它。
- **`macro_closures`** 报告 `complete`、所到达的 `graphs`、`unresolved_targets`、`cycles` 和 `dependency_issues`。依赖包在所提供的 mount 中按不区分大小写的方式查找；需要未挂载库（例如引擎的标准 macro）的 closure 是不完整的，并会指出缺哪个包。
- **非有限浮点数**渲染为 `{"@float": "nan" | "inf" | "-inf"}`，永远不会是 `null`。

默认字段枚举对所有聚焦类共享 65,536 条查询上限。`invalid_array_dimension` 和 `default_field_budget_exceeded` 是 `stage=focus` failure 消息的前缀，不是单独的诊断字段。失败时省略 `focused_defaults`，仍保留 inventory 和完整 focused 分析。宏加载只遍历被调用的图体，每次请求对每个依赖包最多加载一次；未使用的图不会引入依赖失败。解码器的展开上限与诊断码见[资源边界](./limits.md#资源边界)。

## Opaque 区域

每一块未结构化区域都应该说明*为什么*，而不只是*有*。资产报告列出逐区域范围；项目报告按 `(kind, type, reason)` 分组并给出区域数和字节合计，这样 opaque 字节仍然可归因，而不必列出每一段 mesh 尾巴。

没有 decoder 能读出的值是带字节范围的类型化 `@opaque` 值，其字节计入 `coverage.opaque_value_bytes`，与合计 export 级区域的 `opaque_bytes` 分开。确切形状见 [`report-contract.md`](https://github.com/cyber-tao/cc-uax/blob/master/skills/cc-uax/references/report-contract.md)。

coverage 把类自身 serializer 写下的尾巴（`class_payload_bytes`）和属性块未正常关闭后的无归属尾巴（`unattributed_tail_bytes`）分开。后者才是 decoder 漏了东西的信号。

## 退出码

先用退出码判断本次是否生成了报告，再用 `status` 和 coverage 判断证据完整性。

| 退出码 | 含义 |
|---|---|
| `0` | 已生成报告，包括存在证据缺口、软失败、系统缓存告警或使用 `--allow-partial` 接受硬失败的情形。 |
| `2` | `project` 写出报告，但发生映射资产读取、索引、解析失败，或扫描中的挂载、显式 `--cache-file`、聚焦错误。 |
| `1` | 未生成报告。可能是资产不可读或超出范围、项目无法发现、命令行无效、目标已存在或写入失败。 |

参数用法错误在 stderr 打印使用说明。运行时错误会向 stderr 和允许写入的 `--output` 目标发送 `status="error"` 错误文档。拒写或写入失败时仅在 stderr 报错。请勿将旧文件当成本次结果。

`--allow-partial` 仅把 `2` 改为 `0`，保留报告状态与失败列表。插件发现错误属于软失败，会影响完整性，但不增加 `stats.failed`。系统缓存不可用时扫描继续，仅记录警告。
