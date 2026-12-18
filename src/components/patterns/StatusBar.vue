<script setup lang="ts">
import { computed, onMounted } from "vue";
import { useI18n } from "vue-i18n";
import { Cpu, ListTodo, Loader2, MemoryStick, Server, Sparkles } from "@lucide/vue";
import JobsPanel from "@/components/patterns/JobsPanel.vue";
import MiniWindowButton from "@/components/mini/MiniWindowButton.vue";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { useJobsStore } from "@/stores/jobs";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { useSystemStore } from "@/stores/system";
import { useCloudAsrStore } from "@/stores/cloudAsr";
import { formatBytes } from "@/lib/format";

const { t } = useI18n();
const system = useSystemStore();
const jobs = useJobsStore();
// In cloud mode the engine is not started, so its state is not news.
const cloudAsr = useCloudAsrStore();
onMounted(() => void cloudAsr.refresh().catch(() => {}));
const cloud = computed(() =>
  cloudAsr.configured
    ? { cls: "text-success", label: t("status.cloud", { name: cloudAsr.provider?.name ?? "" }) }
    : { cls: "text-warning", label: t("status.cloudNoKey") },
);

const jobsLabel = computed(() => {
  const running = jobs.active.filter((j) => j.status === "running").length;
  const queued = jobs.active.length - running;
  if (running || queued) return [running && `${running} 進行中`, queued && `${queued} 排隊`].filter(Boolean).join("、");
  if (jobs.attention.length) return `${jobs.attention.length} 需要處理`;
  return "無";
});

const engine = computed(() => {
  const s = system.engine;
  if (!s) return { cls: "", label: t("status.checking"), detail: "" };
  switch (s.state) {
    case "ready":
      return { cls: "text-success", label: t("status.engineReady"), detail: `引擎 ${s.info.engineVersion}，Python ${s.info.python}` };
    case "starting":
      return { cls: "", label: t("status.engineStarting"), detail: "" };
    case "stopped":
      return { cls: "text-warning", label: t("status.engineStopped"), detail: "" };
    case "notInstalled":
      return { cls: "text-warning", label: t("status.engineNotInstalled"), detail: s.message };
    case "failed":
      return { cls: "text-destructive", label: t("status.engineFailed"), detail: s.message };
  }
});

const deviceLabel = computed(() => {
  // A measured result wins over what the hardware report suggests.
  const v = system.verdict;
  if (v.kind === "gpu") return t("status.deviceGpuVerified", { name: v.device.name });
  if (v.kind === "cpu") return v.reason === "gpuFailed" ? t("status.deviceCpuGpuFailed") : t("status.deviceCpuVerified");
  if (system.detecting && !system.hardware) return t("status.checking");
  const nv = system.primaryNvidia;
  if (nv?.name) return t("status.deviceGpuDetected", { name: nv.name });
  if (system.hardware) return t("status.deviceCpuOnly");
  return t("common.unknown");
});

const ollama = computed(() => {
  const s = system.ollama;
  if (!s) return { ok: null as boolean | null, label: t("status.checking"), detail: "" };
  if (s.state === "running")
    return { ok: true, label: t("status.ollamaRunning", { version: s.version }), detail: `已安裝模型：${s.models.length} 個` };
  return { ok: false, label: t("status.ollamaNotRunning"), detail: s.message };
});

const ram = computed(() => {
  const m = system.usage?.memory;
  return m ? `${formatBytes(m.totalBytes - m.availableBytes)} / ${formatBytes(m.totalBytes)}` : t("common.unknown");
});

const vram = computed(() => {
  const g = system.usage?.gpuMemory[0];
  return g ? `${formatBytes(g.used)} / ${formatBytes(g.total)}` : null;
});
</script>

<template>
  <footer
    class="flex h-7 shrink-0 items-center gap-4 border-t border-border bg-sidebar px-3 text-xs text-muted-foreground"
    role="status"
    aria-live="polite"
  >
    <RouterLink
      v-if="cloudAsr.cloudMode"
      to="/settings"
      class="flex items-center gap-1.5 rounded-sm hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
    >
      <Sparkles class="size-3.5" aria-hidden="true" />
      {{ t("status.processing") }}：<span :class="cloud.cls">{{ cloud.label }}</span>
    </RouterLink>
    <Tooltip v-else>
      <TooltipTrigger as-child>
        <RouterLink to="/models" class="flex items-center gap-1.5 rounded-sm hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring">
          <Sparkles class="size-3.5" aria-hidden="true" />
          {{ t("status.aiEngine") }}：<span :class="engine.cls">{{ engine.label }}</span>
        </RouterLink>
      </TooltipTrigger>
      <TooltipContent v-if="engine.detail" class="max-w-96">{{ engine.detail }}</TooltipContent>
    </Tooltip>

    <span v-if="!cloudAsr.cloudMode" class="flex items-center gap-1.5">
      <Cpu class="size-3.5" aria-hidden="true" />
      {{ t("status.device") }}：{{ deviceLabel }}
    </span>

    <Tooltip v-if="!cloudAsr.cloudMode || ollama.ok">
      <TooltipTrigger as-child>
        <span class="flex cursor-default items-center gap-1.5" tabindex="0">
          <Server class="size-3.5" aria-hidden="true" />
          {{ t("status.ollama") }}：
          <span
            :class="ollama.ok === true ? 'text-success' : ollama.ok === false ? 'text-destructive' : ''"
          >{{ ollama.label }}</span>
        </span>
      </TooltipTrigger>
      <TooltipContent v-if="ollama.detail">{{ ollama.detail }}</TooltipContent>
    </Tooltip>

    <Popover>
      <PopoverTrigger as-child>
        <button
          type="button"
          class="flex items-center gap-1.5 rounded-sm hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
          :aria-label="`背景作業：${jobsLabel}，開啟作業清單`"
        >
          <Loader2 v-if="jobs.active.length" class="size-3.5 animate-spin text-primary" aria-hidden="true" />
          <ListTodo v-else class="size-3.5" aria-hidden="true" />
          背景作業：<span :class="jobs.attention.length && !jobs.active.length ? 'text-warning' : ''">{{ jobsLabel }}</span>
        </button>
      </PopoverTrigger>
      <PopoverContent side="top" align="start" class="w-auto p-0">
        <JobsPanel />
      </PopoverContent>
    </Popover>

    <MiniWindowButton compact />

    <span class="ml-auto flex items-center gap-1.5">
      <MemoryStick class="size-3.5" aria-hidden="true" />
      {{ t("status.memory") }} {{ ram }}
      <template v-if="vram"> · {{ t("status.vram") }} {{ vram }}</template>
    </span>
  </footer>
</template>
