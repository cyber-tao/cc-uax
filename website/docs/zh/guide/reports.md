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

对项目报告而言，当存在任何 `failures` 条目、任何 `--focus` 问题，或任何 `cache` 阶段之外的扫描 `diagnostics`（例如跳过的符号链接、由多个 `.uproject` 共享的 `Content` 树、无法列出的目录）时，顶层 `status` 会是 `partial`。聚合的 `analysis.status` 只根据资产本身计算，因此报告可能同时出现顶层 `status=partial` 与 `analysis.status=complete`——阅读 `diagnostics` 即可看到原因。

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
  "exports": [ /* 带标签属性、metadata、source_files、member、script、serialization */ ],
  "graphs": [ /* K2/EdGraph；另有 rigvm_graphs、pcg_graphs、state_tree_graphs */ ],
  "coverage": {
    /* 非零的请求/已解码/opaque/失败计数 */
  },
  "diagnostics": [ /* … */ ],
  "capabilities": [ /* 各能力的证据与限制 */ ],
  "known_opaque": [ /* 逐区域字节范围与原因 */ ]
}
```

稀疏输出：空值或默认字段（`null`、`[]`、`false`、`""`、`"None"`、`0`）被省略。缺省字段表示默认值，不是错误。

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

## Opaque 区域

每一块未结构化区域都应该说明*为什么*，而不只是*有*。资产报告列出逐区域范围；项目报告按 `(kind, type, reason)` 分组并给出区域数和字节合计，这样 opaque 字节仍然可归因，而不必列出每一段 mesh 尾巴。

没有 decoder 能读出的值是带字节范围的类型化 `@opaque` 值，其字节计入 `coverage.opaque_value_bytes`，与合计 export 级区域的 `opaque_bytes` 分开。确切形状见 [`report-contract.md`](https://github.com/cyber-tao/cc-uax/blob/master/skills/cc-uax/references/report-contract.md)。

coverage 把类自身 serializer 写下的尾巴（`class_payload_bytes`）和属性块未正常关闭后的无归属尾巴（`unattributed_tail_bytes`）分开。后者才是 decoder 漏了东西的信号。

## 退出码

`status` 描述证据，退出码描述这次运行本身有没有撑住。

| 退出码 | 含义 |
|---|---|
| `0` | 产出了报告**且扫描要做的事都做成了**。包括 `partial`、`unsupported`，以及 `discovery`/`ownership`/`config` 这类软失败。 |
| `2` | `project` 的 hard scan failure：mapped 资产读/索引/解析失败、mount 或 cache 错误，或 `--focus` 未命中。报告仍会写出。 |
| `1` | 没有报告：资产不可读/超范围、项目无法发现、`--mount` 错误、命令行本身非法，或写出失败。 |

`"error"` 只用于致命失败文档，永远不是报告的 `status`。
