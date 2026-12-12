---
title: CLI
description: cc-uax 的两个工作流——分析单个资产，或扫描整个项目。
---

# CLI

`asset` 分析单个文件，`project` 扫描项目。两个命令都支持 `--compact`、`--max-output-bytes <BYTES>`、`-o` / `--output <FILE>` 和 `--overwrite`。可用 `cc-uax asset --help` 和 `cc-uax project --help` 查看完整参数。

`cc-uax --version` 会输出包版本、二进制所构建自的 git 提交的 12 位十六进制修订号（没有 git 元数据的构建显示为 `unknown`；不带 dirty 标记），以及它所写出的资产、项目和索引 schema 版本。当前契约为 `asset schema 18, project schema 19, index schema 33`。保存报告时请一并保留实际的版本输出，以便把报告追溯到对应的二进制。

## 安全写入报告

默认写到标准输出。`-o report.json` 新建文件。如果目标已存在，请换一个文件名。确定要替换普通文件时，使用 `-o report.json --overwrite`。链接、Unreal 源文件、SQLite 数据库和本次缓存及其旁文件均受保护。

读取文件前先检查退出码。`0` 和 `2` 都已写出报告。`1` 表示没有可用的新报告。参数用法错误会在 stderr 显示使用说明。分析失败会向 stderr 和允许写入的目标输出错误 JSON。拒写或写入失败时仅在 stderr 报错，此时旧文件可能仍在。

## 输出预算

`--max-output-bytes <N>` 按 UTF-8 字节限制报告大小，计入 `output`，不计末尾换行。先省略有序字节码操作，再省略属性值、引脚和图元素。缩减大区段时，优先保留 `--focus` 选中的分析，再分配空间给清单。

仅顶层关键证据受保护。`inventory` 或 `focused` 条目被省略时，其中的证据也会一起省略。`output.truncated=true` 表示有内容被省略，或最小报告本身超过预算。此时仍会输出合法 JSON。请结合 `status` 和 coverage 判断分析完整性。详见[报告契约](https://github.com/cyber-tao/cc-uax/blob/master/skills/cc-uax/references/report-contract.md)、[报告](./reports.md)和[教程](./tutorials.md)。

## 分析单个资产

```text
cc-uax asset <FILE> [--view summary|logic|properties|references|full]
```

`--view` 默认为 `full`。选能回答问题的最小 view。

| View | 适用场景 | 主要区段 |
|---|---|---|
| `summary` | 身份、版本、coverage、capabilities | `summary`、`coverage`、`capabilities`、`diagnostics` |
| `logic` | 蓝图 / Niagara / RigVM / StateTree / PCG 图、编译脚本摘要（opcode 直方图与引用，不含有序 operations）以及派生的 `blueprint_semantics` | `graphs`、`rigvm_graphs`、`state_tree_graphs`、`pcg_graphs`、`blueprint_semantics`、`exports[].script`、`exports[].redirector_destination` |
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
  [--mount <PACKAGE_PREFIX=DIR>]...
  [--allow-partial]
  [--cache-file <FILE> | --no-cache]
```

```powershell
# 对 .uproject 目录或 Content 目录执行一次扫描。
# 同一 Content 树下有多个 .uproject 时也能扫描；需要某个描述文件自己的入口点时再显式传入它。
cc-uax project D:/Games/MyGame --output project-report.json
cc-uax project D:/Games/MyGame/MyGame.uproject --output descriptor-report.json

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

项目分析默认采用严格模式。已映射资产读取、索引或解析失败，扫描期间挂载失败、显式 `--cache-file` 出错，或 `--focus` 没有匹配任何包时，报告会保留 `failures`，进程退出 `2`。默认系统缓存出错只产生 `cache` 警告，扫描继续。超出[支持范围](./limits.md)的包作为 `unsupported` 证据进入 `inventory`，单凭此项不会导致非零退出。

`--allow-partial` 仅把项目硬失败的退出码从 `2` 改为 `0`。它会保留 `status`、`failures` 和 coverage，不能绕过输出保护，也不能把退出码 `1` 改为成功。

Focus failure 还包括聚焦包读取/解析失败，以及默认字段枚举错误。一次请求的所有聚焦类共享 65,536 条查询预算。`stage=focus` failure 的消息出现 `invalid_array_dimension` 或 `default_field_budget_exceeded` 时，仍保留 inventory 和完整 focused 资产分析，省略 `focused_defaults`；strict 模式退出 `2`，`--allow-partial` 退出 `0`。缩小 focus 范围可减少查询总数。

项目缓存默认放在操作系统缓存目录。可设置 `CC_UAX_CACHE_ROOT` 改变默认根目录，或用 `--no-cache` 禁用缓存。`--cache-file` 应指向专用的新文件、空文件或可识别的 cc-uax 缓存。遇到无法确认归属的数据库时，请换用新路径。

未变化的包可复用缓存中的引用和分析摘要，包括依赖解析、默认值与宏闭包所需的证据。工具版本或分析、索引 schema 变化时，旧摘要失效。缓存身份切换是原子的，旧写入者不能覆盖新身份的数据。

focus 的分析最多在 8 个线程上并行运行。包读取先取至多 64 KiB，读取范围可信时再扩展至头部表和 export 前缀，否则回退为整文件读取；首次读取可能已经包含后面的字节。`stats.bytes_read` 只统计索引扫描读取，不包括随后的 focus/依赖读取；缓存命中不读任何字节。宏加载仅跟随实际调用的图体，每次聚焦请求对每个依赖包最多加载一次。
