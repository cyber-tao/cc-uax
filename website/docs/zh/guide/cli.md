---
title: CLI
description: cc-uax 的两个工作流——分析单个资产，或扫描整个项目。
---

# CLI

CLI 使用两个明确的工作流。两个命令共用的全局参数：`--compact`、`--max-output-bytes <BYTES>`、`-o` / `--output <FILE>`。完整参数以 `cc-uax asset --help` 和 `cc-uax project --help` 为准。

`cc-uax --version` 会输出包版本、二进制所构建自的 git 提交的 12 位十六进制修订号（没有 git 元数据的构建显示为 `unknown`；不带 dirty 标记），以及它所写出的资产、项目和索引 schema 版本。当前契约为 `asset schema 17, project schema 18, index schema 32`。保存报告时请一并保留实际的版本输出，以便把报告追溯到对应的二进制。

当调用方上下文窗口有限时，用 `--max-output-bytes <N>` 把渲染出的 JSON 限制在 N 个 UTF-8 字节内。输出仍是合法 JSON，保留顶层证据骨架，并在顶层 `output` 块记录 `truncated` 及每个被省略的区段。`output.truncated=true` 只表示渲染预算，不表示证据不完整。

字段级含义、两条已知预算限制以及退出码契约见 [`report-contract.md`](https://github.com/cyber-tao/cc-uax/blob/master/skills/cc-uax/references/report-contract.md)；另见[报告](./reports.md)与[教程](./tutorials.md)。

## 分析单个资产

```text
cc-uax asset <FILE> [--view summary|logic|properties|references|full]
```

`--view` 默认为 `full`。选能回答问题的最小 view。

| View | 适用场景 | 主要区段 |
|---|---|---|
| `summary` | 身份、版本、coverage、capabilities | `summary`、`coverage`、`capabilities`、`diagnostics` |
| `logic` | 蓝图 / Niagara / RigVM / StateTree / PCG 图、编译脚本摘要（opcode 直方图与引用，不含有序 operations）以及派生的 `blueprint_semantics` | `graphs`、`rigvm_graphs`、`state_tree_graphs`、`pcg_graphs`、`blueprint_semantics`、`exports[].script` |
| `properties` | 带标签属性、类默认值、sparse class data、redirector 目标与元数据 | `exports[].properties`、`exports[].sparse_class_data`、`exports[].redirector_destination`、`exports[].metadata`、`exports[].source_files`、`package_metadata` |
| `references` | 该文件的 import 与 soft path | `references`、`imports` |
| `full` | 单个体积可控的资产，含 export `serialization` 与 `reference_evidence` | 以上全部 + 有序字节码 `exports[].script.bytecode.operations`（及 `blueprint_bytecode_operations` capability）、`exports[].serialization`、`reference_evidence` |

```powershell
# 资产身份、状态、coverage 和 capabilities
cc-uax asset Content/Blueprints/BP_Player.uasset --view summary

# 图、节点、exec/data edge、成员引用和 pin 默认值
cc-uax asset Content/Blueprints/BP_Player.uasset --view logic

# 带标签属性和类默认值
cc-uax asset Content/Blueprints/BP_Player.uasset --view properties

# 该文件的 import 与 soft path（仅出边）
cc-uax asset Content/Blueprints/BP_Player.uasset --view references

# 完整强类型报告
cc-uax asset Content/Blueprints/BP_Player.uasset --view full --output BP_Player.json
```

## 分析项目

```text
cc-uax project <PROJECT_OR_CONTENT_DIR>
  [--focus <PACKAGE_OR_GLOB>]...
  [--mount <PACKAGE_PREFIX=RELATIVE_DIR>]...
  [--allow-partial]
  [--cache-file <FILE> | --no-cache]
```

```powershell
# 对 .uproject 目录或 Content 目录执行一次扫描。
# 同一 Content 树下有多个 .uproject 时也能扫描；需要某个描述文件自己的入口点时再显式传入它。
cc-uax project D:/Games/MyGame --output project-report.json
cc-uax project D:/Games/MyGame/MyGame.uproject --output project-report.json

# 复用同一项目索引，并为匹配包附加完整分析。
# --focus 还会为 focus 的 Blueprint 附加 focused_defaults 和 macro_closures。
cc-uax project D:/Games/MyGame --focus "/Game/Blueprints/**"

# 添加显式 package mount
cc-uax project D:/Games/MyGame --mount "/Plugin=Plugins/MyPlugin/Content"
```

显式传入 `.uproject` 文件时，即使同一 Content 树下有多个平台 `.uproject`，也会选中该文件。对目录或 Content 路径，即使存在多个 `.uproject` 也照常扫描：要扫描哪棵 Content 树从未有疑问，只是由哪个描述文件提供入口点不确定，因此扫描会在 `layout.project_file` 缺省的情况下继续，读取共享的 `Config/`，并把候选文件记录为一条 `config` 诊断。

### Mounts

默认挂载是 `/Game` 加上 `Plugins/` 下每一个插件的 content root，挂载名与 Unreal 一致：取自 `.uplugin` 文件的基名，而这个名字常常不等于插件目录名。没有它们，插件里的包对 inventory、邻接和可达性完全不可见。

插件元数据或目录读取错误、遍历超过 8 层嵌套目录，都会保留为带路径的 `discovery` failure。可访问的内容继续扫描，报告为 partial；这些软失败本身仍以 `0` 退出。没有 `Plugins/` 目录是正常情况。

`--mount` 用于追加其他 content root，或重定向其中一个。`=` 后面的路径相对项目根；项目之外的目录（例如 `.uproject` 的 `AdditionalPluginDirectories` 里列出的目录）可以写绝对路径，报告里该 mount 下的路径写成 `<mount /Name>/…`，不会出现绝对目录。显式 mount 是在自动发现的集合上追加（指定同名根时只替换那一个）。`--mount` 语法错误会以退出码 `1` 结束，且不会产出报告。

macro closure 会从 mount 中加载依赖包，因此使用 Unreal 标准 macro（`/Engine/EditorBlueprintResources/StandardMacros`）的 Blueprint，除非挂载了该包，否则其 closure 不完整。带绝对磁盘路径的嵌套 package root 可以使用，只挂载该目录即可避免扫描整个引擎：

```powershell
cc-uax project D:/Games/MyGame --focus "/Game/Blueprints/**" `
  --mount "/Engine/EditorBlueprintResources=C:/UE/Engine/Content/EditorBlueprintResources"
```

### Configured roots

Configured root 同时来自 `GameMapsSettings` 和 `ProjectPackagingSettings` 的 cook 列表（`MapsToCook`、`DirectoriesToAlwaysCook`）。cook 目录会作为一个 configured root 报告，并带 `matched_packages`（该目录下已索引包的数量）；这些包都会作为可达性的起点。

cook 数组按文件顺序执行 `+`（唯一追加）、`.`（追加）、`-`（移除）、`!`（清空）和无前缀赋值（替换），之后才对包路径去重。每个平台基于自己的默认配置副本独立求值。CLI 没有平台选择参数，因此报告取默认与各平台结果的并集，不能视作某一次构建的清单。`ConfigReference.source` 保留一个来源配置路径，优先默认配置，其次按平台排序。归属闭包会传递遍历嵌套的 Level Instance / Packed Level Actor world 及其 World Partition 外部包，保留共享 world，并终止循环。

### Strict 模式与缓存

项目分析默认采用 **strict** 模式。任何已映射资产读取、索引或解析失败，扫描过程中的 mount 或 cache 错误，或 `--focus` 模式未匹配到任何已索引包，都会生成结构化 failure 并以退出码 `2` 结束。本工具按设计不处理的包——UE3、cooked、unversioned、`FileVersionUE4` 低于 214、高于 `FileVersionUE4` 522 或 `FileVersionUE5` 1018、大端或包级压缩——会作为 `unsupported` 证据进入 inventory，进程仍以 `0` 退出（见[范围与限制](./limits.md)）。UE4 格式的包（`FileVersionUE5` = 0，`FileVersionUE4` 214–522）与其他包一样被分析，并带有 `file_version_ue4`。

`--allow-partial` 只是把 hard scan failure 降级为零退出，不会改写 `status`、`failures` 或 coverage。退出码 `1` 表示根本没能产出报告（资产不可读、项目无法发现、`--mount` 语法错误、写出失败）。

Focus failure 还包括聚焦包读取/解析失败，以及默认字段枚举错误。一次请求的所有聚焦类共享 65,536 条查询预算。`stage=focus` failure 的消息出现 `invalid_array_dimension` 或 `default_field_budget_exceeded` 时，仍保留 inventory 和完整 focused 资产分析，省略 `focused_defaults`；strict 模式退出 `2`，`--allow-partial` 退出 `0`。缩小 focus 范围可减少查询总数。

项目缓存默认放在操作系统缓存目录，不写入被分析项目。对未变化的包，fresh cache entry 会复用已验证的引用列表和紧凑逐资产分析摘要（包括支撑 `dependency_resolutions`、`focused_defaults` 和 `macro_closures` 的解析证据）；schema 和分析身份改变后缓存失效。缓存身份切换具有原子性，旧身份的写入者会在覆盖新身份记录之前被拒绝。这是 cache 阶段的 hard failure，遵循相同的 strict/`--allow-partial` 退出规则。使用 `--cache-file` 指定位置，或用 `--no-cache` 完全禁用缓存。设置环境变量 `CC_UAX_CACHE_ROOT` 可以改写默认位置的根目录（适用于 CI 或沙箱运行），其下按项目划分的子目录保持不变。

focus 的分析最多在 8 个线程上并行运行。包读取先取至多 64 KiB，读取范围可信时再扩展至头部表和 export 前缀，否则回退为整文件读取；首次读取可能已经包含后面的字节。`stats.bytes_read` 只统计索引扫描读取，不包括随后的 focus/依赖读取；缓存命中不读任何字节。宏加载仅跟随实际调用的图体，每次聚焦请求对每个依赖包最多加载一次。
