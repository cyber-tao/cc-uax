---
title: 教程
description: 常见 cc-uax 任务的逐步走法。
---

# 教程

Windows、macOS 和 Linux 的参数相同。以下示例使用 PowerShell。请将 `D:/Games/MyGame` 替换为你的项目路径。

`--output` 默认新建文件。重复运行时请换用新文件名，或在确定要替换已有普通报告时加 `--overwrite`。每次都先检查 `$LASTEXITCODE`。只有 `0` 或 `2` 才表示本次生成了报告。

## 1. 先做一次项目扫描

需要引用关系或 reachability 时，不要对每个蓝图单独跑一遍 `cc-uax asset`。先扫整个项目，再下钻。

```powershell
cc-uax project D:/Games/MyGame --output project-report.json
```

按这个顺序读字段：

1. `status`、`stats`、`failures` 和 `diagnostics` — 这次扫描本身有没有撑住，是否有非 `cache` 阶段的扫描诊断把顶层 `status` 标成了 `partial`。
2. `entry_points` — `GameDefaultMap`、`GameInstanceClass`、`GlobalDefaultGameMode` 等配置根。
3. `reachability.configured_roots` 和 `reachability.reachable_runtime_packages` — 这些根实际能到达什么。
4. `analysis` — complete / partial / unsupported / failed 计数、capability 直方图，以及文件版本和引擎发行版分布。
5. `forward` / `reverse`（以及 `value_references` 和 `editor_only_references`） — 整次扫描的跨包邻接。

读取缺省字段前，先确认相应视图已请求这些信息，报告也未用 `@elided` 标记省略相关内容。详见[报告契约](https://github.com/cyber-tao/cc-uax/blob/master/skills/cc-uax/references/report-contract.md)和[报告](./reports.md)。

同一 Content 树下有多个 `.uproject` 时，扫描照常进行：入口点取自共享的 `Config/`，并由一条 `config` 诊断列出候选文件。需要某个描述文件自己的入口点时，再显式传入该文件：

```powershell
cc-uax project D:/Games/MyGame/MyGame.uproject --output descriptor-report.json
```

## 2. 选择资产 view

`--view` 默认为 `full`，体积很大。选能回答问题的最小 view。

```powershell
cc-uax asset Content/Blueprints/BP_Player.uasset --view summary
cc-uax asset Content/Blueprints/BP_Player.uasset --view logic
cc-uax asset Content/Blueprints/BP_Player.uasset --view properties --output BP_Player.props.json
cc-uax asset Content/Blueprints/BP_Player.uasset --view references
```

## 3. 读蓝图执行流

```powershell
cc-uax asset Content/Blueprints/BP_Player.uasset --view logic --output BP_Player.logic.json
```

然后：

1. 先看 `status` 和 `coverage`（`graph_nodes_decoded`、`graph_edges_decoded`、`pins_decoded`）。`partial` 报告仍可用，不要补造缺失的边。
2. 把 `graphs` 里的每一项当成独立的图。身份是 `full_name` / 所属 export，不是显示用的 `name`。不要因为 EventGraph 和某个函数图都有 `BeginPlay` 就把它们接在一起。
3. `edges` 里 `kind=exec` 是控制流；`kind=data`（或 pin 的 `default_value` / `default_object`）是数值、调用目标和 spawn class。
4. 图内连通性看 `edges`。pin 的 `linked_to` 只表示跨图或未解析的连接。
5. `nodes[].member` 是节点调用的函数、事件或变量。自定义事件/函数看 `user_defined_pins`。函数和类 export 上的 `exports[].script` 给出反射的参数/局部变量/类变量声明，以及反汇编后的 Kismet `bytecode`（含按函数归因的 `bytecode.references`）。
6. Control Rig 以 `rigvm_graphs` 和 `links`（`source_pin_path` → `target_pin_path`）为准，不要再把 `graphs` 里的编辑器镜像算一遍。编译后的 VM 字节码保持 `known_opaque`。
7. StateTree / PCG 用 `state_tree_graphs` / `pcg_graphs`。节点的完整带标签属性在对应 `exports[]` 项上，按 `index` 对齐。

还需要类默认值或变量的序列化值时，对同一文件再跑 `--view properties`。只有资产足够小时才用 `--view full`。

## 4. 查谁引用了某个资产

单个文件的出边：

```powershell
cc-uax asset Content/Blueprints/BP_Player.uasset --view references
```

入边（“谁在用它”）需要项目索引。做完一次 `project` 扫描后，用规范包路径查 `reverse`：

```text
reverse["/Game/Blueprints/BP_Player"]  →  引用它的包
forward["/Game/Blueprints/BP_Player"] →  它引用的包
```

`reachability.isolated_project_assets` 和 `reachability.unreachable_project_assets` 只是已扫描 mount 下的图事实，不能当成可以安全删除的证明。软加载、Primary Asset 规则、本地化和运行时拼出来的名字都不在这张图里。`value_references` 和 `reachability.value_reference_only_reachable` 度量只在解码值（如字符串 pin 默认值）里出现、而不在 linker 表中的包路径；`reachability.editor_only_reachable` 列出只经由 UE 记录为 editor-only 的依赖、才能从配置根到达的包。

从未在 UE5 中重新保存的 UE4 格式包（`FileVersionUE5` = 0）与其他包一样被分析：它的属性、图和 linker 引用表都会提供证据，所以它引用的内容可以通过它到达，不会仅仅因为只有 UE4 格式的包指向它就被报告为不可达。

## 5. 从启动地图追踪玩法

```powershell
cc-uax project D:/Games/MyGame --output startup-report.json --focus "/Game/Maps/L_Startup" --focus "/Game/Blueprints/BP_GameMode"
```

1. 解析 `entry_points.defaults`（`GameDefaultMap`、`GameInstanceClass`、`GlobalDefaultGameMode` 等）。平台覆盖在 `entry_points.platforms`。
2. 沿 `reachability.configured_roots` → `reachable_runtime_packages` 走。
3. 把 `ownership_closure` / `reachability.ownership_closure_members` 里的 World Partition 成员算进去（ExternalActors、ExternalObjects，以及已解码 `WorldAsset` / `PackedWorldAsset` 的 Level Instance / Packed Level Actor 子关卡）。
4. 对地图、GameMode 和需要逐步走的蓝图用 `--focus` 附加完整分析。`--focus` 可重复。

## 6. 用 `--focus` 选择包

`--focus` 按规范包路径匹配，忽略 ASCII 字母的大小写，去掉末尾的资产扩展名或对象后缀。`?` 匹配除 `/` 外的一个 Unicode 字符，因此 `/Game/BP_?` 能匹配 `/Game/BP_猫`。`*` 在单个路径段内匹配，`**` 可跨越 `/`。

```powershell
cc-uax project D:/Games/MyGame --focus "/Game/Blueprints/*"
cc-uax project D:/Games/MyGame --focus "/Game/Blueprints/**"
cc-uax project D:/Games/MyGame --focus "/Game/Maps/L_Startup" --focus "/Game/Characters/**"
cc-uax project D:/Games/MyGame --focus "/Game/Blueprints/BP_Player.uasset"
```

一个模式一个都匹配不到，算 hard failure（退出码 `2`），并记入 `failures`（`stage=focus`）。聚焦读取/解析失败、默认字段维度无效或查询超预算，采用同一阶段和退出规则；所有聚焦类共享 65,536 条查询预算。报告仍会写出，`--allow-partial` 将退出码改为 `0` 并保留 failure。匹配到但不在支持范围内的包在 `inventory` 里保持 `unsupported`，不算 focus failure。

## 7. 纳入插件或其他 Content

`Plugins/` 下的插件 content 会自动挂载，挂载名 `/{name}` 取自各自 `.uplugin` 文件的基名。这个名字常常不是目录名——目录叫 `MetaXR` 但内含 `OculusXR.uplugin` 时挂载为 `/OculusXR`——所以请看报告里的 `mounts`，不要猜。

`Plugins/` 之外的 content root，或要重定向某个已发现的根，用 `--mount`：

```powershell
cc-uax project D:/Games/MyGame `
  --mount "/Extra=ExtraContent" `
  --output mounts-report.json
```

`=` 后面的路径相对项目根；项目之外的目录（例如 `.uproject` 的 `AdditionalPluginDirectories` 里列出的目录）可以写绝对路径，报告里该 mount 下的路径写成 `<mount /Name>/…`，不会出现绝对目录。显式 mount 是在自动发现的集合上追加（指定同名根时只替换那一个）。`--mount` 语法错误会以退出码 `1` 结束，且不会产出报告。

## 8. 把报告限制在上下文窗口内

```powershell
cc-uax project D:/Games/MyGame --focus "/Game/Blueprints/BP_Player" --compact --max-output-bytes 200000 --output bp.json
cc-uax asset Content/Blueprints/BP_Player.uasset --view logic --max-output-bytes 80000
```

`--compact` 去掉缩进和换行。`--max-output-bytes` 先省略有序字节码操作，再省略属性值、引脚和图元素。缩减大区段时，优先保留聚焦分析。只有顶层关键证据受保护。`output.truncated=true` 表示有细节被省略，或最小报告已超过预算。查看 `@elided` 标记定位缺失内容，再缩小 `--view` 或 `--focus` 范围，或增加预算。分析的完整性由 `status` 和 coverage 反映。

## 9. 把 status、coverage 和退出码一起看

| 现象 | 含义 | 下一步 |
|---|---|---|
| `status=complete`，退出码 `0` | 请求的证据已解码 | 直接使用图 / 引用 |
| `status=partial`，退出码 `0` | 报告可用，但有具名缺口（`known_opaque`、某区域失败等） | 结论里保留缺口，不要补造缺失路径 |
| `status=unsupported`，退出码 `0`（`project`） | 扫描到的每个包都超出支持范围 | 当作限制，不是崩溃 |
| 对 cooked / UE3 / 超范围包执行 `asset` 时退出码 `1` | 没有报告：本工具按设计不处理它 | 改扫整个项目：同一个包会作为 `unsupported` 证据进入 inventory |
| 退出码 `2`（`project`） | 已写出报告。映射资产的读取、解析或索引失败，挂载、显式 `--cache-file` 或聚焦分析出错 | 检查 `failures` 并修正相应输入 |
| 退出码 `1` | 没有本次报告 | 查看 stderr 中的用法说明或错误 JSON。检查输入、挂载和输出路径，勿读取旧文件 |

超出支持范围的包不会产出 `status=unsupported` 的资产报告：`cc-uax asset` 无法为它生成报告，会以退出码 `1` 输出 error 文档；而 `cc-uax project` 会把它记入 `inventory` 并标为 `unsupported` 附带原因，进程仍以 `0` 退出。

`--allow-partial` 只会把 `2` 改为 `0`，保留 `status`、`failures` 和 coverage。拒写或写入失败时仍退出 `1`，仅向 stderr 报错。

## 10. 控制项目缓存

```powershell
# 默认：操作系统缓存目录，不会写进 Unreal 项目
cc-uax project D:/Games/MyGame --output system-cache-report.json

# 指定缓存文件
cc-uax project D:/Games/MyGame --cache-file D:/caches/mygame-uax.sqlite --output custom-cache-report.json

# 不用缓存（CI，或刚改过 decoder）
cc-uax project D:/Games/MyGame --no-cache --output uncached-report.json
```

系统缓存不可用时，扫描继续并记录 `cache` 警告。显式 `--cache-file` 出错属于硬失败。请指定新的专用路径或可识别的 cc-uax 缓存，避免使用其他程序的数据库。

对未变化的包，fresh cache entry 会复用已验证的引用列表和紧凑逐资产分析摘要。包读取先取至多 64 KiB，再扩展至可信的头部表和 export 前缀，或回退为整文件读取。`stats.bytes_read` 只统计索引扫描读取，不含随后的 focus/依赖读取；缓存命中不读任何字节。其他进程切换缓存分析身份后，旧身份的写入者不能覆盖其中的记录。

## 11. 从源码 checkout 运行

```powershell
cargo run -p cc-uax-cli --release --locked -- project D:/Games/MyGame --output checkout-report.json
cargo run -p cc-uax-cli --release --locked -- asset Content/Blueprints/BP_Player.uasset --view logic
```

## 12. 在 Claude Code 或 Codex 里用

安装完整的 [`skills/cc-uax/`](https://github.com/cyber-tao/cc-uax/tree/master/skills/cc-uax) 目录。先让 Agent 扫项目，再要求它引用 `graphs[].edges`、包路径以及 `coverage` / `diagnostics`，而不是凭节点显示名猜测。

## 13. 解释 Blueprint 的默认值从何而来

```powershell
cc-uax project D:/Games/MyGame --focus "/Game/Blueprints/BP_Player" --compact --output bp-defaults.json
```

`focused_defaults` 为每个 focus 的 Blueprint 类给出一个列表（键为 `/Game/Blueprints/BP_Player.BP_Player_C`），每个属性一条结果。阅读每条结果的 `source`：

- `explicit_serialized`：该类自己的 CDO 保存了这个值（`value` 即保存的值，包括显式的 0 或 false）。
- `inherited_parent_cdo`：某个 Blueprint 父类的 CDO 保存了它；`source_class` 指明该父类，`inheritance_chain` 显示查找路径。
- `declared_default_omitted` 表示声明属性的类没有保存该值。查看 `unresolved_reason`。只有 `omitted_equals_type_default` 才能推断类型的空值。`struct_value_missing` 表示缺少结构体数据，`declared_not_serialized` 表示属性已弃用或跳过序列化。保留这两种未决原因，不能补成零或 `false`。
- `native_default_unknown`：链上没有任何已索引的 Blueprint 类声明该属性，所以取值是 C++ 类默认值，它不在资产里。基于它的结论应视为 partial。
- `unresolved`：读 `unresolved_reason`（例如 CDO 不完整或缺少父类包）。

如果 Blueprint 调用了 macro，它的 `macro_closures` 条目会说明是否找到了全部 macro 主体；使用标准 macro 的 closure，请挂载引擎的 `EditorBlueprintResources`（见 [CLI](./cli.md#mounts)）来补全。

## 14. 找出损坏的 redirector 和缺失的包

```powershell
$cli = (Get-Command cc-uax -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
& $cli project D:/Games/MyGame --compact --output dependencies.json
if ($LASTEXITCODE -notin 0, 2) { throw "No report from this run. Check stderr." }
$report = Get-Content -LiteralPath dependencies.json -Raw -Encoding UTF8 -ErrorAction Stop | ConvertFrom-Json
if ($LASTEXITCODE -eq 2) { $report.failures }
$report.dependency_resolutions |
  Where-Object { $_.resolution.status -ne 'resolved' } |
  Select-Object source_package, @{n='target';e={$_.resolution.serialized_target}}, @{n='status';e={$_.resolution.status}}
```

`dependency_resolutions` 只列出值得阅读的引用：重定向链（`resolution.redirect_chain`）和未解析的引用。`missing_package` 表示该包属于某个已挂载的根但没有被索引；`redirect_cycle`、`null_redirect_destination` 和 `redirect_destination_undecoded` 是损坏的 redirector；`package_unavailable` 表示目标解析失败或不受支持。`object_not_serialized` 只说明已保存的 export 表里没有该对象（构造函数或 PostLoad 可能在运行时创建它），所以不要把它报告为损坏的证据。来源路径 `/redirectors` 表示 redirector export，`/references` 表示 linker 表引用，`/exports/...` 表示某个 export 内的值。`forward` 和 `reverse` 不会被重定向改写。
