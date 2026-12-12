<script setup lang="ts">
import { computed, onBeforeUnmount, ref, useId } from 'vue'
import { useData } from 'vitepress'

const { lang } = useData()
const zh = computed(() => lang.value.startsWith('zh'))
const id = useId()
const tabs = ['win', 'unix', 'src'] as const
type Tab = (typeof tabs)[number]
const tab = ref<Tab>('win')
const feedback = ref<'copied' | 'failed' | null>(null)
let request = 0
let timer: number | undefined

const commands = {
  win: "& ([scriptblock]::Create((Invoke-RestMethod 'https://raw.githubusercontent.com/cyber-tao/cc-uax/master/install.ps1')))",
  unix: 'curl -fsSL https://raw.githubusercontent.com/cyber-tao/cc-uax/master/install.sh | bash',
  src: 'cargo build -p cc-uax-cli --release --locked',
} as const

const labels = computed(() =>
  zh.value
    ? {
        win: 'Windows', unix: 'macOS / Linux', src: '源码构建', group: '安装方式',
        copy: '复制', copied: '已复制', select: '选中命令',
        failed: '无法写入剪贴板。请选中命令后手动复制。',
        source: '在已克隆的 cc-uax 仓库根目录中运行。',
      }
    : {
        win: 'Windows', unix: 'macOS / Linux', src: 'From source', group: 'Installation method',
        copy: 'Copy', copied: 'Copied', select: 'Select command',
        failed: 'Clipboard unavailable. Select the command and copy it manually.',
        source: 'Run from the root of your cc-uax checkout.',
      },
)

function clearFeedback() {
  // A pending clipboard request can finish after a tab switch or another copy.
  request++
  window.clearTimeout(timer)
  feedback.value = null
}

onBeforeUnmount(clearFeedback)

function selectTab(key: Tab) {
  clearFeedback()
  tab.value = key
}

function moveTab(event: KeyboardEvent, index: number) {
  let next: number
  switch (event.key) {
    case 'ArrowRight': next = (index + 1) % tabs.length; break
    case 'ArrowLeft': next = (index + tabs.length - 1) % tabs.length; break
    case 'Home': next = 0; break
    case 'End': next = tabs.length - 1; break
    default: return
  }
  event.preventDefault()
  selectTab(tabs[next])
  document.getElementById(`${id}-tab-${tab.value}`)?.focus()
}

async function copy() {
  clearFeedback()
  const current = request
  try {
    await navigator.clipboard.writeText(commands[tab.value])
    if (current !== request) return
    feedback.value = 'copied'
    timer = window.setTimeout(clearFeedback, 1600)
  } catch {
    if (current === request) feedback.value = 'failed'
  }
}

function selectCommand() {
  const command = document.getElementById(`${id}-command-${tab.value}`)
  const selection = window.getSelection()
  if (!command || !selection) return
  const range = document.createRange()
  range.selectNodeContents(command)
  selection.removeAllRanges()
  selection.addRange(range)
}
</script>

<template>
  <div class="install">
    <div class="tabs" role="tablist" :aria-label="labels.group">
      <button
        v-for="(key, index) in tabs"
        :key="key"
        :id="`${id}-tab-${key}`"
        type="button"
        role="tab"
        :aria-controls="`${id}-panel-${key}`"
        :aria-selected="tab === key"
        :tabindex="tab === key ? 0 : -1"
        :class="{ active: tab === key }"
        @click="selectTab(key)"
        @keydown="moveTab($event, index)"
      >
        {{ labels[key] }}
      </button>
    </div>
    <div
      v-for="key in tabs"
      v-show="tab === key"
      :key="key"
      :id="`${id}-panel-${key}`"
      role="tabpanel"
      :aria-labelledby="`${id}-tab-${key}`"
    >
      <div class="row">
        <code :id="`${id}-command-${key}`">{{ commands[key] }}</code>
        <button type="button" class="copy" @click="copy">
          {{ feedback === 'copied' ? labels.copied : labels.copy }}
        </button>
      </div>
      <p v-if="key === 'src'" class="note">{{ labels.source }}</p>
    </div>
    <div role="status">
      <span v-if="feedback === 'copied'" class="visually-hidden">{{ labels.copied }}</span>
      <p v-if="feedback === 'failed'" class="note">
        {{ labels.failed }}
        <button type="button" @click="selectCommand">{{ labels.select }}</button>
      </p>
    </div>
  </div>
</template>

<style scoped>
.install {
  width: 100%;
  border: 1px solid var(--vp-c-border);
  border-radius: 14px;
  background: color-mix(in srgb, var(--vp-c-bg-elv) 88%, transparent);
  overflow: hidden;
}

.tabs {
  display: flex;
  gap: 4px;
  padding: 8px 8px 0;
}

.tabs button {
  appearance: none;
  border: 0;
  background: transparent;
  color: var(--vp-c-text-2);
  font: inherit;
  font-size: 13px;
  font-weight: 500;
  padding: 8px 12px;
  border-radius: 9px 9px 0 0;
  cursor: pointer;
}

.tabs button.active {
  color: var(--vp-c-text-1);
  background: color-mix(in srgb, var(--vp-c-brand-1) 12%, transparent);
  box-shadow: inset 0 -2px var(--vp-c-brand-1);
}

.row {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 12px 14px 14px;
}

.row code {
  flex: 1;
  min-width: 0;
  font-family: var(--vp-font-family-mono);
  font-size: 12px;
  line-height: 1.45;
  color: var(--vp-c-brand-1);
  overflow-wrap: anywhere;
  user-select: all;
}

.copy {
  flex-shrink: 0;
  appearance: none;
  border: 1px solid var(--vp-c-border);
  background: var(--vp-c-bg);
  color: var(--vp-c-text-1);
  font: inherit;
  font-size: 12px;
  font-weight: 600;
  padding: 6px 10px;
  border-radius: 8px;
  cursor: pointer;
}

.copy:hover {
  border-color: var(--vp-c-brand-1);
}

.note {
  margin: 0;
  padding: 0 14px 14px;
  font-size: 13px;
  line-height: 1.5;
}

.note button {
  color: var(--vp-c-brand-1);
  text-decoration: underline;
}

@media (max-width: 400px) {
  .tabs button {
    flex: 1 1 auto;
    font-size: 12px;
    padding-inline: 5px;
  }
}
</style>
