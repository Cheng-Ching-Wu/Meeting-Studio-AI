<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { Cpu, MemoryStick, Server, Sparkles } from "@lucide/vue";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { useSystemStore } from "@/stores/system";
import { formatBytes } from "@/lib/format";

const { t } = useI18n();
const system = useSystemStore();

// The AI engine (Python sidecar) is not wired up yet: say so instead of pretending.
const engineLabel = computed(() => t("status.aiEngineNotSetup"));

const deviceLabel = computed(() => {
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
    <span class="flex items-center gap-1.5">
      <Sparkles class="size-3.5" aria-hidden="true" />
      {{ t("status.aiEngine") }}：<span class="text-warning">{{ engineLabel }}</span>
    </span>

    <span class="flex items-center gap-1.5">
      <Cpu class="size-3.5" aria-hidden="true" />
      {{ t("status.device") }}：{{ deviceLabel }}
    </span>

    <Tooltip>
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

    <span class="ml-auto flex items-center gap-1.5">
      <MemoryStick class="size-3.5" aria-hidden="true" />
      {{ t("status.memory") }} {{ ram }}
      <template v-if="vram"> · {{ t("status.vram") }} {{ vram }}</template>
    </span>
  </footer>
</template>
