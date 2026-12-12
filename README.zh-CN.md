<div align="center">

# cc-uax

**让 Claude Code、Codex 读懂 Unreal 项目背后的蓝图与资产关系。**

[![Rust](https://img.shields.io/badge/Rust-2024%20edition-CE422B?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![CI](https://img.shields.io/github/actions/workflow/status/cyber-tao/cc-uax/ci.yml?branch=master&label=CI)](https://github.com/cyber-tao/cc-uax/actions/workflows/ci.yml)
[![UE](https://img.shields.io/badge/UE-4.0–5.9-0E1128?logo=unrealengine&logoColor=white)](https://www.unrealengine.com/)
[![License: MIT](https://img.shields.io/badge/license-MIT-2ea44f)](LICENSE)

[网站](https://cyber-tao.github.io/cc-uax/zh/) · [English](README.md) · **简体中文**

</div>

`cc-uax` 是面向 AI 编程 Agent 的独立 Unreal Engine 资产分析工具。它直接读取有版本信息、未 Cook 的 `.uasset` 和 `.umap` 文件，将已保存的蓝图逻辑、变量默认值和项目引用关系转成**结构化 JSON**，无需启动 Unreal Editor。

[为什么需要 cc-uax？](#为什么需要-cc-uax) · [UE 方案对比](#与引擎导出方案相比) · [快速开始](#快速开始) · [支持范围](#支持范围与证据) · [文档](#文档)

## 为什么需要 cc-uax？

C++ 和配置只描述了 Unreal 项目的一部分。事件执行流、蓝图变量、动画结构和资产依赖也保存在二进制资产中。Agent 排查问题或准备修改代码时，同样需要这部分上下文。

`cc-uax` 将这些资产纳入调查：沿执行流与数据连接追踪逻辑，查明默认值继承自哪个父蓝图，或找出引用某个包的资产。报告保留证据所属的图、对象与属性，并明确标出尚未解决的缺口。

## 可以用它调查什么

| 问题 | cc-uax 提供的证据 |
|---|---|
| 这个蓝图事件接下来会执行什么？ | 已保存的节点、执行／数据连接、成员引用、引脚默认值、宏、Timeline 与编译后的 Kismet 字节码。 |
| 这个蓝图的默认值从哪里来？ | 显式保存的值、父 CDO 继承、蓝图声明默认值被省略，以及原生默认值未知。 |
| 哪些资产引用了这个包？ | 项目级前向／反向引用、依赖解析、可达性，以及 World Partition / Level Instance 归属关系。 |
| 这个图是如何配置的？ | 受支持的 PCG、StateTree、RigVM/ControlRig 和 Niagara 编辑器图，以及解码后的属性和具名限制。 |

局部问题可以使用单资产视图；跨文件追踪关系时，使用共享的项目索引。有序字节码指令位于 `full` 视图，以及 `project --focus` 附加的完整分析中。

## 与引擎导出方案相比

调查**已保存的资产数据**时，cc-uax 提供：

- **更轻的部署**：无需安装 UE、添加项目插件或编译项目 C++ 代码。
- **适合反复调查**：直接读取文件，Agent 下钻资产时可以复用已缓存的项目索引。
- **聚焦问题的上下文**：用 `--view` / `--focus` 选择证据，用 `--max-output-bytes` 设置 JSON 输出预算。被省略的部分会明确标记。

### 导出速度约为 UE 方案的 100–130 倍，峰值内存减少约 99.6%

**同样 370 个包：cc-uax 约 0.83 秒，UE 5.7.4 导出方案约 82–111 秒。**

| 指标 | cc-uax | UE 5.7.4 自定义导出器 |
|---|---:|---:|
| Full 批量导出，两轮范围 | **0.829–0.836 秒** | 81.80–110.83 秒 |
| 主进程峰值工作集 | **41.78 MiB** | 9.72–10.07 GiB |

测试于 2026-10-22，在同一台 Windows 机器上使用快照 `2bd9b96`。按对应轮次计算，**导出速度为对照的 98.6–132.5 倍**。cc-uax 读取保存文件，自定义导出器在官方引擎内读取加载后的对象，因此两者的输出范围不同。

另一项独立的 **3,992 包项目索引测试**中，应用缓存未命中耗时 **1.310 秒**、命中耗时 **0.351 秒**，均为三轮中位数。命中缓存后不再读取资产文件，除缓存统计外，报告内容与首次扫描一致。

同一轮验证还检查了 Agent 理解逻辑所需的细节：

- **有序字节码**：641 个非空保存函数、49,936 个操作、31,525 个操作数，核查了保存／VM 两套偏移及原始包中的编码。
- **蓝图和动画结构**：10 个 Timeline 关联、265 个动画节点、11 个稀疏 CDO 数据区，以及覆盖 16 个引用图、180 个节点成员的宏依赖闭包。完整外部宏图可通过挂载并 focus 对应宏库获取。
- **默认值溯源**：457 个查询追溯了 231 项显式保存、76 项父 CDO 继承，另将 150 项默认值保留为未知，没有编造值；真实保存的 `false` 和 `0.0` 均得到保留。当前报告进一步区分蓝图声明默认值被省略与原生默认值未知。

**让 cc-uax 成为 Agent 快速、轻量的蓝图与资产关系读取工具；涉及原生初始化、PostLoad、最终编译或运行行为时，再用 UE 核验。**

<details>
<summary>测试方法与数据说明</summary>

测试于 2026-10-22，使用 `2bd9b96` 实现快照。语料包括 368 个 ClashOfPets 项目包及两个引用的 Engine 宏库。两端各运行两个新进程：cc-uax core 通过单进程 Full 批量入口导出；UE 则由 `UnrealEditor-Cmd.exe` 以 NullRHI 运行自定义 commandlet。按对应轮次计算，速度比为 132.5 倍和 98.6 倍。

耗时包含启动、加载／分析和 JSON 写入，不含构建、清单生成及输入哈希计算。操作系统和引擎共享缓存未清空；常驻编辑器可以摊薄启动成本。3,992 包项目索引为另一项独立测试，使用新建 SQLite 缓存和后续命中扫描，取三轮中位数。

结果仅对应这份语料和快照，仍保留未比较字段与加载阶段差异，不代表运行态等价、完整覆盖或当前发行版的通用性能。实验导出器和语料不随仓库分发。

</details>

## 快速开始

### 1. 安装工具与 Agent Skill

预编译发行版支持 **Windows x64、Linux x64/ARM64，以及 macOS Intel/Apple Silicon**。安装脚本会校验发行包的 SHA-256，并安装二进制程序以及供 Claude Code、Codex 和 Agents 兼容客户端使用的完整 Skill。

**Windows PowerShell**

```powershell
& ([scriptblock]::Create((Invoke-RestMethod 'https://raw.githubusercontent.com/cyber-tao/cc-uax/master/install.ps1')))
```

**Linux / macOS**

```bash
curl -fsSL https://raw.githubusercontent.com/cyber-tao/cc-uax/master/install.sh | bash
```

确认已安装的程序可以从 `PATH` 找到：

```bash
cc-uax --version
```

如果 Shell 安装脚本提示将 `~/.local/bin` 加入 `PATH`，请先完成该步骤。安装位置、固定版本、源码构建和卸载方法见[安装指南](website/docs/zh/guide/install.md)。

### 2. 扫描项目

在 Unreal 项目目录，也就是包含 `.uproject` 文件的目录中运行：

```bash
cc-uax project . --output project-report.json
```

退出码为 `0` 或 `2` 时，可打开 `project-report.json` 查看本次资产清单、双向引用、依赖解析和诊断。退出码 `2` 表示存在硬失败，先查看 `failures`。退出码 `1` 表示没有可用的新报告，请检查标准错误输出。

`--output` 默认新建文件。重复运行时请选择新文件名，或明确要替换已有普通报告时加 `--overwrite`。输入资产和缓存仍受保护。缓存默认写入操作系统的缓存目录。

### 3. 为 Agent 提供聚焦证据

从报告的资产清单中选择一个真实包路径，用它替换下面的 `/Game/Blueprints/BP_Player`：

```bash
cc-uax project . --focus /Game/Blueprints/BP_Player --max-output-bytes 60000 --output player-context.json
```

聚焦报告会附加完整资产分析、默认值溯源和宏闭包。使用输出预算时，请检查 `output.truncated`；如果需要的细节被省略，可以改用更窄的视图或增加预算。

分析单个资产时，将下面的文件路径替换为项目 `Content` 目录中真实存在的资产：

```bash
# 已保存的图与语义摘要
cc-uax asset Content/Blueprints/BP_Player.uasset --view logic

# 完整报告，包含有序字节码指令
cc-uax asset Content/Blueprints/BP_Player.uasset --view full --output blueprint.json
```

使用结果前，请结合 `status`、coverage、capabilities 和 diagnostics 判断。退出码为零，并不意味着所有请求的细节都已解码。详见[阅读报告](website/docs/zh/guide/reports.md)。

## 与编程 Agent 一起使用

安装随附的 Skill 后，可以让 Claude Code 或 Codex 使用 cc-uax 调查项目：

> 使用 cc-uax，沿已保存的执行流和引用的宏追踪这个蓝图事件。
>
> 找出这个子蓝图的默认值从哪里继承，并给出来源类。
>
> 找出哪些资产引用了这个包，并指出尚未解决的依赖。

Skill 要求 Agent 先收集项目证据，再描述玩法或资产使用情况。手动安装时，请复制完整的 [`skills/cc-uax/`](skills/cc-uax/) 目录，包括 `agents/` 和 `references/`。在源码工作区中，`bash dev-install.sh` / `.\dev-install.ps1` 会安装程序并链接工作区中的 Skill。客户端目录与配置方法见 [Skill 指南](website/docs/zh/guide/skill.md)。

## 支持范围与证据

cc-uax 支持**有版本信息、未 Cook 的 UE4.0–5.9 编辑器包**。Cooked 或无版本包、UE3 及更早版本、未知的更新文件版本、大端包以及包级压缩均不在支持范围内。精确的版本门槛与已验证发行版见[范围与限制](website/docs/zh/guide/limits.md)。

报告区分 `complete`、`partial` 和 `unsupported`。`complete` 表示所请求视图的证据没有未解决的缺口；不透明区域仍会作为具名限制保留。资产保存的数据并不包含引擎构造函数或 PostLoad 可能创建的所有对象和值。

外部依赖必须可用，才能完成解析。例如，追踪 Unreal 标准宏需要挂载对应的 Engine 宏库。[CLI 指南](website/docs/zh/guide/cli.md)解释挂载、缓存行为和退出码；[报告字段契约（英文）](skills/cc-uax/references/report-contract.md)定义字段、输出预算和 schema 版本。

## 文档

| 任务 | 指南 |
|---|---|
| 安装、固定版本、从源码构建或卸载 | [安装指南](website/docs/zh/guide/install.md) |
| 选择视图、聚焦资产，或配置挂载与缓存 | [CLI 参考](website/docs/zh/guide/cli.md) |
| 逐步完成项目调查 | [使用教程](website/docs/zh/guide/tutorials.md) |
| 理解证据、覆盖率与未解决的缺口 | [阅读报告](website/docs/zh/guide/reports.md) |
| 检查支持格式与能力边界 | [范围与限制](website/docs/zh/guide/limits.md) |
| 配置 Claude Code、Codex 或其他兼容客户端 | [Agent Skill](website/docs/zh/guide/skill.md) |
| 理解三个 crate 的工作区结构 | [架构](website/docs/zh/guide/architecture.md) |

这些指南也发布在[文档网站](https://cyber-tao.github.io/cc-uax/zh/)。

## 开发

从源码构建需要 **Rust 1.88 或更高版本**。请遵循[源码构建步骤](website/docs/zh/guide/install.md#从源码构建)，以及 [CLAUDE.md](CLAUDE.md) 中的工程规范。

提交改动前运行：

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
python -m unittest discover -s tools
```

## 许可

[MIT](LICENSE)
