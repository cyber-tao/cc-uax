---
title: 架构
description: 三个 crate 的 workspace 与单向依赖。
---

# 架构

仓库是包含三个职责层的虚拟 Cargo workspace：

```text
cc-uax/
├── crates/
│   ├── cc-uax-core/       # 绑定字节的包解析、强类型值、图和 coverage
│   ├── cc-uax-project/    # 项目发现、清单、邻接、归属、依赖解析和缓存策略
│   └── cc-uax-cli/        # asset/project 命令与 JSON 渲染
├── skills/
│   └── cc-uax/            # 完整 Claude Code / Codex skill 包
├── tools/                 # UE 版本/字节码/原生结构体/BPGC 子类表生成脚本与语料验收 harness
└── website/               # VitePress 文档站点
```

依赖方向保持单向：

```text
cc-uax-cli ──> cc-uax-project ──> cc-uax-core
      └────────────────────────> cc-uax-core
```

- `cc-uax-core` 不负责文件系统扫描、SQLite、CLI 参数或 JSON 呈现策略。
- `cc-uax-project` 负责 mount、项目发现、共享清单扫描、引用邻接、World Partition 与 Level Instance / PLA 归属闭包、reachability/resource 摘要、逐资产解析证据、`dependency_resolutions`（重定向链与缺失包分类）、聚焦蓝图的默认值溯源（`focused_defaults`）、已保存宏闭包（`macro_closures`）和缓存位置。
- `cc-uax-cli` 负责选择 view/focus、附加请求的完整资产分析、退出语义和强类型报告渲染。

核心公开类型包括 `PackageView<'a>`、`AssetAnalysis`、`DecodedValue`、`LogicGraph`、`GraphNode`、`GraphEdge` 和 `ParseCoverage`。`PackageView<'a>` 将解析和解码绑定到同一份字节，避免调用方用 A 文件解析结果解码 B 文件。

## 从旧版 schema 迁移 API

资产 schema 18 和项目 schema 19 表示当前报告语义。索引 schema 33 会使旧的分析摘要失效。SQLite 的 `user_version` 仍为 5。写入前会检查缓存归属，旧版未标记的缓存还需核验表结构与工具身份。

`ProjectIndex::resolve_class_default_fields(&[String])` 返回 `Result<BTreeMap<String, Vec<DefaultValueResolution>>, DefaultFieldError>`。调用方须传播或处理 `InvalidArrayDimension` 和 `BudgetExceeded`，不能把查询失败变成成功的空默认值。65,536 条查询预算覆盖传入的整个类列表。CLI 将这些错误记录为 `stage=focus`，保留报告，strict 模式退出 `2`，`--allow-partial` 退出 `0`。

`ProjectLayout::plugin_content_roots()` 返回 `(Vec<PluginContentRoot>, Vec<ScanFailure>)`。直接调用方须随 roots 保留发现失败。`MountTable::default_for` 和 `MountTable::resolve` 会自动保留它们；不经过 `ProjectScanner` 使用 mounts 时，可通过 `discovery_failures()` 读取。

迁移调用脚本时，为 `--output` 使用新文件名。需要替换已有普通文件时显式加 `--overwrite`。只有退出码为 `0` 或 `2` 才能读取本次报告。详见 [CLI](./cli.md) 和[报告](./reports.md)。

`website/` 中的公开站点不是 Cargo workspace 成员，由 GitHub Actions（`.github/workflows/pages.yml`）构建并发布到 GitHub Pages。在本地开发站点：

```bash
bun install --cwd website
bun run --cwd website dev
bun run --cwd website build
```

贡献者应同时阅读 [`CLAUDE.md`](https://github.com/cyber-tao/cc-uax/blob/master/CLAUDE.md) 中的解析约束。
