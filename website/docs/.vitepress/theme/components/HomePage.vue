<script setup lang="ts">
import { computed } from 'vue'
import { useData, withBase } from 'vitepress'
import InstallTabs from './InstallTabs.vue'

const { lang, site } = useData()
const zh = computed(() => lang.value.startsWith('zh'))
const prefix = computed(() => (zh.value ? '/zh' : ''))

function href(path: string) {
  const suffix = site.value.cleanUrls ? '' : '.html'
  return withBase(`${prefix.value}${path}${suffix}`)
}

const benchmarkRuns = [
  { parserSeconds: 0.8363347, engineSeconds: 110.8256943, parserBytes: 43810816, engineBytes: 10817449984 },
  { parserSeconds: 0.8292726, engineSeconds: 81.8016613, parserBytes: 43810816, engineBytes: 10435416064 },
]

function benchmarkMean(field: keyof typeof benchmarkRuns[number]) {
  return benchmarkRuns.reduce((total, run) => total + run[field], 0) / benchmarkRuns.length
}

const bytesPerMiB = 1024 ** 2
const bytesPerGiB = 1024 ** 3

const t = computed(() =>
  zh.value
    ? {
        eyebrow: 'Unreal Engine 4 / 5 · 资产分析工具',
        title: ['让 AI 读懂蓝图', '与项目资产'],
        lede: 'cc-uax 是面向 Claude Code、Codex 等编程 Agent 的 Unreal 资产分析工具。直接读取 .uasset / .umap，将已保存的蓝图逻辑、变量默认值和项目引用关系转成可追溯的结构化 JSON，无需启动 Unreal Editor。',
        install: '安装',
        docs: '命令参考',
        github: 'GitHub',
        previewTitle: '从资产文件到 Agent 上下文',
        previewInput: '输入：已保存的编辑器资产',
        previewItems: [
          { title: '蓝图逻辑', body: '节点与执行流、宏、Timeline、字节码' },
          { title: '变量默认值', body: '显式保存的值、继承来源与未知项' },
          { title: '项目资产关系', body: '前向 / 反向引用、依赖与归属' },
        ],
        previewOutput: '输出：结构化 JSON',
        previewConsumer: 'Claude Code · Codex · 其他编程 Agent',
        previewHint: 'UE4.0–5.9 · 独立 CLI · MIT',
        comparisonTitle: '相比引擎导出：部署更轻，读取更快',
        comparisonBody: '当目标是让 Agent 调查已保存的资产时，cc-uax 用独立 CLI 完成读取、项目索引和 JSON 输出，减少引擎导出流程中的环境准备与启动加载成本。',
        advantages: [
          { title: '部署简单', body: '无需安装 UE、添加项目插件或编译项目 C++ 代码。' },
          { title: '适合反复调查', body: '直接读取资产文件，项目索引支持缓存，方便 Agent 多次下钻。' },
          { title: '按问题提供上下文', body: '用 view / focus 选择证据，再用输出预算控制 JSON 大小。' },
        ],
        benchmarkTitle: '同一批 370 个包 · UE 5.7.4',
        benchmarkSnapshot: '2026-10-22 · 实现快照 2bd9b96',
        speedRatio: '约 100–130×',
        speedLabel: '批量导出速度',
        memoryRatio: '约 99.6%',
        memoryLabel: '更少峰值内存 · 约为 UE 的 1/240',
        timeChart: '导出耗时',
        memoryChart: '峰值内存',
        engineLabel: 'UE 自定义导出器',
        seconds: '秒',
        chartSummary: '两轮均值 · 越短越好',
        chartNote: '柱长从 0 线性绘制；内存按统一字节单位换算。两轮原始范围见测试说明。',
        benchmarkHint: 'Windows · 每轮新进程 · 主进程峰值工作集',
        evidenceTitle: '对照验证：从字节码到变量默认值',
        evidenceIntro: '执行流、时间轴、动画和默认值，都能追溯到已保存的资产数据。',
        evidence: [
          { value: '641 个函数', title: '49,936 条有序字节码指令', body: '保留操作数、序列化偏移和 VM 偏移，让 Agent 顺着编译后的执行逻辑调查。' },
          { value: '10 个 Timeline', title: '265 个动画节点 · 11 个 sparse CDO', body: '关联时间轴与蓝图，展开动画结构和已保存的稀疏类默认数据。' },
          { value: '457 次默认值查询', title: '保存值、继承值、未知值分开', body: '231 个显式保存，76 个父 CDO 继承；150 个保留为未知，不凭空补值。' },
        ],
        methodTitle: '查看对照方法与适用边界',
        methodRuns: '本次测试使用 368 个 ClashOfPets 项目包与 2 个引用的引擎宏库。两轮完整批量导出中，cc-uax 用时 0.829–0.836 秒，峰值内存 41.78 MiB。UE 用时 81.80–110.83 秒，峰值内存 9.72–10.07 GiB。逐轮速度比为 98.6–132.5 倍。结果仅适用于 2026-10-22 的 2bd9b96 实现快照与这批样本。',
        methodBackend: 'cc-uax 使用 core 库的单进程批量测试程序；UE 端是由官方 UnrealEditor-Cmd.exe 承载的自定义 commandlet，并启用 NullRHI。官方可执行文件本身并非现成的蓝图解析导出器。',
        methodTiming: '每轮启动新进程，耗时包含启动、加载或分析及 JSON 写入；内存为 Windows 主进程峰值工作集。操作系统与共享引擎缓存未清空。这是一个项目、一个引擎版本的端到端对照；常驻编辑器可以摊薄启动成本。',
        methodLimits: 'cc-uax 分析磁盘保存的数据，UE 导出的是引擎加载后的对象。原生初始化、PostLoad、最终编译与运行时行为仍应由 UE 验证。默认值数量也是该快照的结果；当前报告会进一步区分蓝图声明后省略保存的默认值。',
        whyTitle: '为什么只读源码还不够？',
        whyBody:
          'C++ 和配置只描述了 Unreal 项目的一部分。交互流程、蓝图变量和资产依赖也保存在二进制资产里。cc-uax 将这些证据带进 Agent 的上下文，帮助它把源码与资产中的逻辑联系起来，调查问题、梳理玩法并评估修改影响。',
        questionsTitle: '让 Agent 有据可查',
        questions: ['这个蓝图事件接下来执行什么？', '子蓝图的默认值从哪里继承？', '哪些资产引用了它，修改会影响谁？'],
        scope:
          '范围：有版本信息、未 Cook 的 UE4.0–5.9 编辑器包（FileVersionUE4 214–522，FileVersionUE5 1000–1018）。范围之外的包会被拒绝而不是猜着解析。',
        featuresTitle: '它提供什么',
        features: [
          {
            k: '01',
            title: '强类型包分析',
            body: '包元数据、import/export、带标签属性、CDO sparse_class_data、对象引用、诊断和字节覆盖率。',
          },
          {
            k: '02',
            title: '按图隔离的逻辑',
            body: 'K2/EdGraph 节点始终归属具体图；同时解码编译后的蓝图脚本（Kismet 字节码）与派生语义。',
          },
          {
            k: '03',
            title: '专用适配器',
            body: 'RigVM / ControlRig、StateTree、PCG 和 Niagara 编辑器图——只在序列化证据充分时展开。',
          },
          {
            k: '04',
            title: '项目级索引',
            body: '一次扫描建立清单、前向/反向邻接（含值级与 editor-only 边）、可达性、归属闭包与依赖解析。',
          },
          {
            k: '05',
            title: '显式不确定性',
            body: '每份报告都有 schema、status、coverage 和 diagnostics。known_opaque 是限制，不是成功。',
          },
          {
            k: '06',
            title: 'Agent Skill',
            body: '随附 skill 要求 Agent 先收集项目证据，再描述玩法或资源使用。',
          },
        ],
        flowTitle: '两个明确的工作流',
        assetTitle: '分析单个资产',
        assetBody: '按 view 选择最小必要证据：身份、图、属性、引用，或完整报告。',
        projectTitle: '分析整个项目',
        projectBody: '一次扫描，再按 --focus 下钻完整分析、默认值溯源与宏闭包。默认挂载 /Game 和每个插件 Content。',
        archTitle: '单向依赖',
        archBody: '三个 crate，职责分开。core 从不依赖项目扫描或 CLI 呈现。',
        archMore: '查看架构',
        archCliDesc: '命令、view / focus、JSON 渲染',
        archProjectDesc: '发现、清单、邻接、归属、依赖解析、缓存',
        archCoreDesc: '绑定字节的解析、图、coverage',
        ctaTitle: '先扫项目，再下钻资产',
        ctaBody: '需要引用或可达性时，不要对每个蓝图单独跑一遍 asset。',
        tutorials: '使用教程',
      }
    : {
        eyebrow: 'Unreal Engine 4 / 5 · Asset analysis',
        title: ['Unreal asset context', 'for your coding agent'],
        lede: 'cc-uax is a standalone Unreal asset analyzer for Claude Code, Codex, and other coding agents. It reads .uasset and .umap files and turns saved Blueprint logic, variable defaults, and project references into structured JSON, without starting Unreal Editor.',
        install: 'Install',
        docs: 'CLI reference',
        github: 'GitHub',
        previewTitle: 'From asset files to agent context',
        previewInput: 'Input: saved editor assets',
        previewItems: [
          { title: 'Blueprint logic', body: 'Nodes, execution flow, macros, Timelines, bytecode' },
          { title: 'Variable defaults', body: 'Saved values, inheritance sources, and unknowns' },
          { title: 'Project asset relationships', body: 'Forward / reverse references, dependencies, ownership' },
        ],
        previewOutput: 'Output: structured JSON',
        previewConsumer: 'Claude Code · Codex · Other coding agents',
        previewHint: 'UE4.0–5.9 · Standalone CLI · MIT',
        comparisonTitle: 'Compared with an engine export: lighter setup, faster reads',
        comparisonBody: 'When an agent needs to investigate saved assets, cc-uax handles reading, project indexing, and JSON output in a standalone CLI, reducing the setup and startup costs of an engine export pipeline.',
        advantages: [
          { title: 'Simple to deploy', body: 'No UE installation, project plugin, or project C++ build required.' },
          { title: 'Built for repeated investigation', body: 'Read asset files directly and reuse a cached project index as the agent drills in.' },
          { title: 'Context chosen for the question', body: 'Select evidence with view / focus, then bound the JSON with an output budget.' },
        ],
        benchmarkTitle: 'The same 370 packages · UE 5.7.4',
        benchmarkSnapshot: '2026-10-22 · implementation 2bd9b96',
        speedRatio: '~100–130×',
        speedLabel: 'export speed',
        memoryRatio: '~99.6%',
        memoryLabel: 'less peak memory · about 1/240 of UE',
        timeChart: 'Export time',
        memoryChart: 'Peak memory',
        engineLabel: 'Custom UE exporter',
        seconds: 's',
        chartSummary: 'Two-run mean · shorter is better',
        chartNote: 'Zero-based linear bars; memory is scaled in the same byte units. See the method below for both run ranges.',
        benchmarkHint: 'Windows · fresh processes · main-process peak working set',
        evidenceTitle: 'Validated details, from bytecode to variable defaults',
        evidenceIntro: 'Inspect execution flow, Timelines, animation structure, and defaults with evidence tied to saved asset data.',
        evidence: [
          { value: '641 functions', title: '49,936 ordered bytecode operations', body: 'Operands, serialized offsets, and VM offsets give an agent a path through compiled Blueprint logic.' },
          { value: '10 Timelines', title: '265 animation nodes · 11 sparse CDOs', body: 'Timeline associations, animation structure, and saved sparse class defaults remain available to inspect.' },
          { value: '457 default queries', title: 'Saved, inherited, and unknown', body: '231 explicitly saved values, 76 inherited from parent CDOs, and 150 left unknown instead of invented.' },
        ],
        methodTitle: 'Comparison method and boundaries',
        methodRuns: 'The batch contained 368 ClashOfPets project packages and two referenced Engine macro libraries. Two full exports took cc-uax 0.829–0.836 s at 41.78 MiB and UE 81.80–110.83 s at 9.72–10.07 GiB. Paired runs gave 98.6–132.5× the export speed. These results apply only to this sample and the implementation at 2bd9b96 on 2026-10-22.',
        methodBackend: 'cc-uax used its core library in a single-process batch harness. The UE backend was a custom commandlet hosted by the official UnrealEditor-Cmd.exe with NullRHI; the official executable is not itself a ready-made Blueprint parsing exporter.',
        methodTiming: 'Each run started a fresh process. Time includes startup, loading or analysis, and JSON writes; memory is the Windows main-process peak working set. OS and shared engine caches were not reset. This is an end-to-end comparison of one project and engine version; a persistent editor can amortize startup costs.',
        methodLimits: 'cc-uax analyzes saved files; UE exports engine-loaded objects. Use UE to verify native initialization, PostLoad, final compilation, and runtime behavior. Default-query counts also describe that snapshot; current reports further distinguish omitted Blueprint-declared defaults.',
        whyTitle: 'Why source code is only part of the picture',
        whyBody:
          'C++ and configuration describe only part of an Unreal project. Event flow, Blueprint variables, and asset dependencies also live in binary packages. cc-uax brings that evidence into your agent\'s context, connecting source code with asset logic for debugging, gameplay analysis, and change impact investigation.',
        questionsTitle: 'Give your agent evidence to investigate',
        questions: ['What executes next in this Blueprint event?', 'Where does this child Blueprint inherit its default?', 'Which assets reference this one, and what could a change affect?'],
        scope:
          'Scope: versioned, uncooked UE4.0–5.9 editor packages (FileVersionUE4 214–522, FileVersionUE5 1000–1018). Anything outside that range is rejected rather than guessed at.',
        featuresTitle: 'What it provides',
        features: [
          {
            k: '01',
            title: 'Typed package analysis',
            body: 'Metadata, imports/exports, tagged properties, CDO sparse_class_data, object references, diagnostics, and byte coverage.',
          },
          {
            k: '02',
            title: 'Graph-aware logic',
            body: 'K2/EdGraph nodes stay in their owning graph, alongside decoded Blueprint script (Kismet bytecode) and derived semantics.',
          },
          {
            k: '03',
            title: 'Specialized adapters',
            body: 'RigVM / ControlRig, StateTree, PCG, and Niagara editor graphs — only where serialized evidence supports them.',
          },
          {
            k: '04',
            title: 'Project indexing',
            body: 'One scan builds inventory, forward/reverse adjacency (with value and editor-only edges), reachability, ownership closure, and dependency resolutions.',
          },
          {
            k: '05',
            title: 'Explicit uncertainty',
            body: 'Every report carries a schema, status, coverage, and diagnostics. known_opaque is a limitation, not success.',
          },
          {
            k: '06',
            title: 'Agent skill',
            body: 'The bundled skill makes Claude Code and Codex gather project evidence before describing gameplay.',
          },
        ],
        flowTitle: 'Two explicit workflows',
        assetTitle: 'Analyze one asset',
        assetBody: 'Pick the smallest --view that answers the question: summary, logic, properties, references, or full.',
        projectTitle: 'Analyze a project',
        projectBody: 'Scan once, then drill in with --focus for full analyses, default provenance, and macro closures. Default mounts are /Game plus every plugin Content root.',
        archTitle: 'One-way dependencies',
        archBody: 'Three crates, separated on purpose. Core never owns filesystem scanning or JSON presentation.',
        archMore: 'See architecture',
        archCliDesc: 'Commands, views / focus, JSON rendering',
        archProjectDesc: 'Discovery, inventory, adjacency, ownership, resolutions, cache',
        archCoreDesc: 'Byte-bound parsing, graphs, coverage',
        ctaTitle: 'Scan the project first, then drill in',
        ctaBody: 'Do not run asset once per Blueprint when you need references or reachability.',
        tutorials: 'Tutorials',
      },
)

const benchmarkCharts = computed(() => [
  {
    id: 'time',
    title: t.value.timeChart,
    maximum: 120,
    ticks: ['0', '30', '60', '90', `120 ${t.value.seconds}`],
    rows: [
      { id: 'parser', label: 'cc-uax', value: benchmarkMean('parserSeconds'), display: `${benchmarkMean('parserSeconds').toFixed(2)} ${t.value.seconds}` },
      { id: 'engine', label: t.value.engineLabel, value: benchmarkMean('engineSeconds'), display: `${benchmarkMean('engineSeconds').toFixed(2)} ${t.value.seconds}` },
    ],
  },
  {
    id: 'memory',
    title: t.value.memoryChart,
    maximum: 12,
    ticks: ['0', '3', '6', '9', '12 GiB'],
    rows: [
      { id: 'parser', label: 'cc-uax', value: benchmarkMean('parserBytes') / bytesPerGiB, display: `${(benchmarkMean('parserBytes') / bytesPerMiB).toFixed(2)} MiB` },
      { id: 'engine', label: t.value.engineLabel, value: benchmarkMean('engineBytes') / bytesPerGiB, display: `${(benchmarkMean('engineBytes') / bytesPerGiB).toFixed(2)} GiB` },
    ],
  },
])
</script>

<template>
  <div class="landing">
    <div class="glow" aria-hidden="true" />

    <section class="hero">
      <div class="copy">
        <p class="eyebrow">{{ t.eyebrow }}</p>
        <h1><span v-for="line in t.title" :key="line">{{ line }}</span></h1>
        <p class="lede">{{ t.lede }}</p>
        <div class="actions">
          <a class="btn primary" :href="href('/guide/install')">{{ t.install }}</a>
          <a class="btn ghost" :href="href('/guide/cli')">{{ t.docs }}</a>
          <a class="btn ghost" href="https://github.com/cyber-tao/cc-uax" target="_blank" rel="noreferrer">
            {{ t.github }}
          </a>
        </div>
        <InstallTabs />
      </div>

      <aside class="panel asset-preview" :aria-label="t.previewTitle">
        <header>
          <span class="dot" />
          <span class="dot gold" />
          <span class="dot blue" />
          <strong>{{ t.previewTitle }}</strong>
        </header>
        <p class="preview-input">
          <span>{{ t.previewInput }}</span>
          <code>.uasset / .umap</code>
        </p>
        <ul class="preview-items">
          <li v-for="item in t.previewItems" :key="item.title">
            <strong>{{ item.title }}</strong>
            <span>{{ item.body }}</span>
          </li>
        </ul>
        <p class="preview-output">
          <strong>{{ t.previewOutput }}</strong>
          <span>{{ t.previewConsumer }}</span>
        </p>
        <p class="hint">{{ t.previewHint }}</p>
      </aside>
    </section>

    <section class="why">
      <div>
        <h2>{{ t.whyTitle }}</h2>
        <p>{{ t.whyBody }}</p>
      </div>
      <aside class="questions">
        <strong>{{ t.questionsTitle }}</strong>
        <ul>
          <li v-for="question in t.questions" :key="question">{{ question }}</li>
        </ul>
      </aside>
    </section>

    <section class="comparison">
      <div>
        <h2>{{ t.comparisonTitle }}</h2>
        <p>{{ t.comparisonBody }}</p>
        <ul class="advantages">
          <li v-for="item in t.advantages" :key="item.title">
            <strong>{{ item.title }}</strong>
            <span>{{ item.body }}</span>
          </li>
        </ul>
      </div>
      <aside :aria-label="t.benchmarkTitle">
        <div class="panel">
          <header>
            <span class="dot" />
            <span class="dot gold" />
            <span class="dot blue" />
            <strong>{{ t.benchmarkTitle }}</strong>
          </header>
          <p class="meta">{{ t.benchmarkSnapshot }}</p>
          <div class="benchmark-metrics">
            <div>
              <strong>{{ t.speedRatio }}</strong>
              <span>{{ t.speedLabel }}</span>
            </div>
            <div>
              <strong>{{ t.memoryRatio }}</strong>
              <span>{{ t.memoryLabel }}</span>
            </div>
          </div>
          <figure v-for="chart in benchmarkCharts" :key="chart.id" class="benchmark-chart">
            <figcaption>
              <h3>{{ chart.title }}</h3>
              <span>{{ t.chartSummary }}</span>
            </figcaption>
            <div v-for="row in chart.rows" :key="row.id" class="benchmark-row">
              <div class="bar-label">
                <span>{{ row.label }}</span>
                <strong :class="row.id">{{ row.display }}</strong>
              </div>
              <div class="bar-track" aria-hidden="true">
                <div class="bar-fill" :class="row.id" :style="{ width: `${row.value / chart.maximum * 100}%` }" />
              </div>
            </div>
            <div class="bar-axis" aria-hidden="true">
              <span v-for="(tick, index) in chart.ticks" :key="tick" :style="{ left: `${index / (chart.ticks.length - 1) * 100}%` }">{{ tick }}</span>
            </div>
          </figure>
          <p class="chart-note">{{ t.chartNote }}</p>
          <p class="hint">{{ t.benchmarkHint }}</p>
        </div>
      </aside>
    </section>

    <section class="evidence">
      <h2>{{ t.evidenceTitle }}</h2>
      <p class="evidence-intro">{{ t.evidenceIntro }}</p>
      <div class="grid evidence-grid">
        <article v-for="item in t.evidence" :key="item.value">
          <span>{{ item.value }}</span>
          <h3>{{ item.title }}</h3>
          <p>{{ item.body }}</p>
        </article>
      </div>
      <details class="benchmark-method">
        <summary>{{ t.methodTitle }}</summary>
        <p>{{ t.methodRuns }}</p>
        <p>{{ t.methodBackend }}</p>
        <p>{{ t.methodTiming }}</p>
        <p>{{ t.methodLimits }}</p>
      </details>
    </section>

    <section>
      <h2>{{ t.featuresTitle }}</h2>
      <div class="grid">
        <article v-for="item in t.features" :key="item.k">
          <span>{{ item.k }}</span>
          <h3>{{ item.title }}</h3>
          <p>{{ item.body }}</p>
        </article>
      </div>
      <p class="scope">{{ t.scope }}</p>
    </section>

    <section>
      <h2>{{ t.flowTitle }}</h2>
      <div class="flows">
        <a class="flow" :href="href('/guide/cli')">
          <code>cc-uax asset</code>
          <h3>{{ t.assetTitle }}</h3>
          <p>{{ t.assetBody }}</p>
        </a>
        <a class="flow" :href="href('/guide/tutorials')">
          <code>cc-uax project</code>
          <h3>{{ t.projectTitle }}</h3>
          <p>{{ t.projectBody }}</p>
        </a>
      </div>
    </section>

    <section class="arch">
      <div>
        <h2>{{ t.archTitle }}</h2>
        <p>{{ t.archBody }}</p>
        <a class="more" :href="href('/guide/architecture')">{{ t.archMore }}</a>
      </div>
      <ol>
        <li>
          <strong>cc-uax-cli</strong>
          <span>{{ t.archCliDesc }}</span>
        </li>
        <li>
          <strong>cc-uax-project</strong>
          <span>{{ t.archProjectDesc }}</span>
        </li>
        <li>
          <strong>cc-uax-core</strong>
          <span>{{ t.archCoreDesc }}</span>
        </li>
      </ol>
    </section>

    <section class="cta">
      <h2>{{ t.ctaTitle }}</h2>
      <p>{{ t.ctaBody }}</p>
      <div class="actions">
        <a class="btn primary" :href="href('/guide/install')">{{ t.install }}</a>
        <a class="btn ghost" :href="href('/guide/tutorials')">{{ t.tutorials }}</a>
      </div>
    </section>
  </div>
</template>

<style scoped>
.landing {
  position: relative;
  max-width: 1120px;
  margin: 0 auto;
  padding: 96px 24px 80px;
}

.glow {
  pointer-events: none;
  position: absolute;
  inset: -40px auto auto 10%;
  width: min(720px, 80vw);
  height: 420px;
  background: radial-gradient(circle at 30% 30%, rgba(62, 224, 178, 0.16), transparent 58%),
    radial-gradient(circle at 80% 20%, rgba(122, 162, 255, 0.14), transparent 50%);
  filter: blur(8px);
}

section {
  position: relative;
  margin-bottom: 88px;
}

h2 {
  margin: 0 0 20px;
  font-size: 28px;
  letter-spacing: -0.04em;
  line-height: 1.2;
}

.hero,
.comparison {
  display: grid;
  grid-template-columns: minmax(0, 1.05fr) minmax(280px, 0.95fr);
  gap: 48px;
  align-items: center;
}

.eyebrow {
  margin: 0 0 14px;
  color: var(--vp-c-brand-1);
  font-family: var(--vp-font-family-mono);
  font-size: 12px;
  letter-spacing: 0.08em;
  text-transform: uppercase;
}

h1 {
  margin: 0 0 18px;
  font-size: clamp(36px, 5vw, 56px);
  line-height: 1.05;
  letter-spacing: -0.045em;
}

h1 span {
  display: block;
}

.lede,
.why p,
.comparison p,
.scope,
.arch p,
.cta p,
.grid p,
.flow p {
  color: var(--vp-c-text-2);
  line-height: 1.65;
}

.lede {
  margin: 0 0 28px;
  font-size: 18px;
}

.actions {
  display: flex;
  flex-wrap: wrap;
  gap: 10px;
  margin-bottom: 22px;
}

.btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-height: 42px;
  padding: 0 16px;
  border-radius: 999px;
  font-weight: 600;
  font-size: 14px;
  text-decoration: none;
  border: 1px solid transparent;
}

.btn.primary {
  background: var(--vp-c-brand-1);
  color: var(--vp-c-bg);
}

.btn.primary:hover {
  background: var(--vp-c-brand-2);
}

.btn.ghost {
  border-color: var(--vp-c-border);
  color: var(--vp-c-text-1);
}

.btn.ghost:hover,
.more:hover {
  border-color: var(--vp-c-brand-1);
  color: var(--vp-c-brand-1);
}

.panel {
  border: 1px solid #243049;
  border-radius: 20px;
  background: linear-gradient(180deg, #101628, #0b1020);
  padding: 18px 18px 16px;
  box-shadow: 0 24px 80px rgba(0, 0, 0, 0.35);
  color: #eef2f8;
}

.panel header {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 8px;
}

.dot {
  width: 8px;
  height: 8px;
  flex-shrink: 0;
  border-radius: 50%;
  background: var(--uax-mint);
}

.dot.gold {
  background: var(--uax-gold);
}

.dot.blue {
  background: var(--uax-blue);
}

.panel strong {
  margin-left: 6px;
  font-family: var(--vp-font-family-mono);
  font-size: 13px;
}

.preview-input {
  display: grid;
  gap: 8px;
  margin: 24px 0;
  color: #9aa6c2;
  font-size: 12px;
}

.preview-input code {
  color: var(--uax-mint);
  font-size: 24px;
  line-height: 1.3;
}

.preview-items,
.advantages {
  display: grid;
  gap: 18px;
  margin: 24px 0;
  padding: 0;
  list-style: none;
}

.preview-items li,
.advantages li {
  display: grid;
  gap: 5px;
  padding-left: 14px;
  border-left: 2px solid var(--vp-c-brand-1);
}

.preview-items strong {
  margin: 0;
  font-family: inherit;
  font-size: 16px;
}

.preview-items span,
.preview-output span,
.advantages span {
  font-size: 13px;
  line-height: 1.6;
}

.preview-items span,
.preview-output span {
  color: #c9d3e8;
}

.preview-output {
  display: grid;
  gap: 8px;
  margin: 24px 0 18px;
  padding-top: 18px;
  border-top: 1px solid #243049;
}

.preview-output strong {
  margin: 0;
  color: var(--uax-mint);
  font-size: 16px;
}

.advantages span {
  color: var(--vp-c-text-2);
}

.benchmark-metrics {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
  gap: 20px;
  margin: 28px 0;
}

.benchmark-metrics strong {
  display: block;
  margin: 0 0 10px;
  color: var(--uax-mint);
  font-size: clamp(22px, 3vw, 36px);
  letter-spacing: -0.06em;
  line-height: 1.15;
  white-space: nowrap;
}

.benchmark-metrics span {
  display: block;
  color: #c9d3e8;
  font-size: 13px;
  line-height: 1.5;
}

.meta,
.hint {
  margin: 0;
  color: #9aa6c2;
  font-size: 12px;
}

.hint {
  margin-top: 8px;
}

.benchmark-chart {
  margin: 24px 0;
  padding-top: 20px;
  border-top: 1px solid #243049;
}

.benchmark-chart figcaption,
.bar-label {
  display: flex;
  justify-content: space-between;
  align-items: baseline;
  gap: 12px;
}

.benchmark-chart figcaption {
  flex-wrap: wrap;
  gap: 4px 12px;
  margin-bottom: 16px;
}

.benchmark-chart h3 {
  margin: 0;
  font-size: 15px;
  font-weight: 600;
}

.benchmark-chart figcaption span,
.bar-axis,
.comparison .chart-note {
  color: #9aa6c2;
  font-size: 11px;
}

.benchmark-row + .benchmark-row {
  margin-top: 14px;
}

.bar-label {
  margin-bottom: 7px;
  font-size: 12px;
}

.bar-label strong {
  margin: 0;
  font-size: 13px;
  white-space: nowrap;
}

.bar-label .parser {
  color: var(--uax-mint);
}

.bar-label .engine {
  color: var(--uax-blue);
}

.bar-track {
  height: 18px;
  background: repeating-linear-gradient(to right, rgba(154, 166, 194, 0.18) 0 1px, transparent 1px 25%);
}

.bar-fill {
  height: 100%;
  border-radius: 0 4px 4px 0;
}

.bar-fill.parser {
  background: var(--uax-mint);
}

.bar-fill.engine {
  background: var(--uax-blue);
}

.bar-axis {
  position: relative;
  height: 16px;
  margin-top: 7px;
  font-family: var(--vp-font-family-mono);
}

.bar-axis span {
  position: absolute;
  transform: translateX(-50%);
  white-space: nowrap;
}

.bar-axis span:first-child {
  transform: none;
}

.bar-axis span:last-child {
  transform: translateX(-100%);
}

.comparison .chart-note {
  margin: 0 0 14px;
  line-height: 1.6;
}

.evidence-intro {
  margin: -4px 0 22px;
  color: var(--vp-c-text-2);
  line-height: 1.65;
}

.evidence-grid span {
  font-size: 19px;
  font-weight: 600;
  letter-spacing: -0.04em;
}

.benchmark-method {
  margin-top: 22px;
  padding: 16px 20px;
  border: 1px solid var(--vp-c-border);
  border-radius: 14px;
  color: var(--vp-c-text-2);
  font-size: 14px;
  line-height: 1.65;
}

.benchmark-method summary {
  cursor: pointer;
  color: var(--vp-c-text-1);
  font-weight: 600;
}

.benchmark-method p {
  margin: 14px 0 0;
}

.why {
  display: grid;
  grid-template-columns: 1.2fr 0.8fr;
  gap: 28px;
  align-items: start;
}

.questions {
  margin: 0;
  padding: 18px 20px;
  border: 1px solid var(--vp-c-border);
  border-left: 3px solid var(--vp-c-brand-1);
  border-radius: 14px;
  background: var(--vp-c-bg-soft);
  color: var(--vp-c-text-2);
  font-size: 14px;
  line-height: 1.6;
}

.questions strong {
  color: var(--vp-c-text-1);
}

.questions ul {
  display: grid;
  gap: 12px;
  margin: 16px 0 0;
  padding-left: 18px;
  list-style: disc;
}

.scope {
  margin: 20px 0 0;
  font-size: 13px;
}

.grid {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 14px;
}

.grid article {
  padding: 18px 18px 16px;
  border: 1px solid var(--vp-c-border);
  border-radius: 16px;
  background: var(--vp-c-bg-soft);
}

.grid span {
  color: var(--vp-c-brand-1);
  font-family: var(--vp-font-family-mono);
  font-size: 12px;
}

.grid h3,
.flow h3 {
  margin: 8px 0 8px;
  font-size: 18px;
  letter-spacing: -0.03em;
}

.grid p,
.flow p {
  margin: 0;
  font-size: 14px;
}

.flows {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 14px;
}

.flow {
  display: block;
  padding: 22px;
  border: 1px solid var(--vp-c-border);
  border-radius: 16px;
  text-decoration: none;
  color: inherit;
  background: var(--vp-c-bg-soft);
}

.flow:hover {
  border-color: var(--vp-c-brand-1);
}

.flow code {
  color: var(--vp-c-brand-1);
  font-size: 13px;
}

.arch {
  display: grid;
  grid-template-columns: 0.85fr 1.15fr;
  gap: 28px;
  align-items: center;
}

.arch ol {
  list-style: none;
  margin: 0;
  padding: 0;
  display: grid;
  gap: 10px;
}

.arch li {
  display: grid;
  gap: 4px;
  padding: 14px 16px;
  border: 1px solid var(--vp-c-border);
  border-radius: 14px;
  background: var(--vp-c-bg-soft);
}

.arch li strong {
  font-family: var(--vp-font-family-mono);
  font-size: 14px;
}

.arch li span {
  color: var(--vp-c-text-2);
  font-size: 13px;
}

.more {
  display: inline-block;
  margin-top: 14px;
  color: var(--vp-c-brand-1);
  font-weight: 600;
  text-decoration: none;
}

.cta {
  text-align: center;
  padding: 36px 20px 8px;
}

.cta .actions {
  justify-content: center;
  margin-bottom: 0;
}

@media (max-width: 920px) {
  .hero,
  .comparison,
  .why,
  .arch,
  .grid,
  .flows {
    grid-template-columns: minmax(0, 1fr);
  }

  .landing {
    padding-top: 48px;
  }

  .hero {
    gap: 32px;
  }
}

@media (max-width: 480px) {
  .landing {
    padding-inline: 16px;
    overflow-wrap: anywhere;
  }

  .benchmark-metrics {
    gap: 12px;
  }

  .benchmark-metrics strong {
    font-size: clamp(18px, 5.5vw, 24px);
  }
}
</style>
