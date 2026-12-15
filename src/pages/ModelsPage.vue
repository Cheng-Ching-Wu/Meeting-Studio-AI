<script setup lang="ts">
import { computed, onMounted } from "vue";
import { AlertTriangle, Cpu, HardDrive, MemoryStick, MonitorCog, RefreshCw } from "@lucide/vue";
import PageHeader from "@/components/patterns/PageHeader.vue";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Skeleton } from "@/components/ui/skeleton";
import { useSystemStore } from "@/stores/system";
import { formatBytes, orUnknown } from "@/lib/format";
import { gpuUsable, sameGpu } from "@/lib/engine";
import { recommendationKey } from "@/lib/recommend";
import ChatGptSettings from "@/components/settings/ChatGptSettings.vue";
import CloudSummaryModels from "@/components/settings/CloudSummaryModels.vue";
import HfTokenCard from "@/components/models/HfTokenCard.vue";
import ModelItem from "@/components/models/ModelItem.vue";
import EngineCard from "@/components/models/EngineCard.vue";
import { useModelsStore } from "@/stores/models";
import type { GpuInfo, ModelKind } from "@/types/backend";

const system = useSystemStore();
const hw = computed(() => system.hardware);

const vendorLabel: Record<string, string> = {
  nvidia: "NVIDIA",
  amd: "AMD",
  intel: "Intel",
  microsoft: "Microsoft",
  qualcomm: "Qualcomm",
  other: "其他",
};

function nvidiaFor(name: string) {
  return hw.value?.nvidia?.devices.find((d) => d.name === name) ?? null;
}

const probe = computed(() => system.probe);

/** Compatibility of one display adapter, from the probe when there is one. */
function compatibility(g: GpuInfo): { label: string; tone: "ok" | "bad" | "none" } {
  if (g.vendor !== "nvidia") return { label: "此版本僅支援 NVIDIA CUDA", tone: "none" };
  const p = probe.value;
  if (!p || system.probeStale) return { label: "推論相容性：尚未測試", tone: "none" };
  const nv = nvidiaFor(g.name);
  const d = p.cudaDevices.find((x) => sameGpu(nv?.uuid, x.uuid)) ?? p.cudaDevices.find((x) => x.name === g.name);
  if (!d) return { label: "推論相容性：AI 引擎看不到此顯示卡", tone: "bad" };
  return gpuUsable(p, d) ? { label: "推論相容性：已驗證（CUDA）", tone: "ok" } : { label: "推論相容性：未通過測試", tone: "bad" };
}

const models = useModelsStore();

const GROUPS: { kind: ModelKind; title: string; description: string }[] = [
  { kind: "asr", title: "語音辨識", description: "把語音轉成文字。" },
  { kind: "diarization", title: "講者分離", description: "判斷每段話由哪位講者說出。" },
  { kind: "alignment", title: "字詞對齊", description: "取得每個字的時間點。" },
  { kind: "vad", title: "語音偵測", description: "略過靜音與雜音。" },
  { kind: "summary", title: "摘要", description: "產生會議摘要，透過 Ollama 在本機執行。" },
];

const groups = computed(() =>
  GROUPS.map((g) => ({ ...g, items: models.models.filter((m) => m.kind === g.kind) })).filter((g) => g.items.length),
);

const otherOllama = computed(() => {
  const s = system.ollama;
  if (s?.state !== "running") return [];
  const known = new Set(models.models.filter((m) => m.provider === "ollama").map((m) => m.source));
  return s.models.filter((o) => !known.has(o.name));
});

onMounted(() => {
  if (!system.ollama) system.refreshOllama();
  system.refreshEngine();
  models.start();
});
</script>

<template>
  <div>
    <PageHeader title="模型管理" description="偵測到的硬體與可用的 AI 模型。推論相容性以實際載入測試為準，不依顯示卡名稱判斷。">
      <template #actions>
        <Button variant="outline" size="sm" :disabled="system.detecting" @click="system.detectHardware()">
          <RefreshCw class="size-4" :class="system.detecting && 'animate-spin'" />重新偵測
        </Button>
      </template>
    </PageHeader>

    <div class="flex flex-col gap-6 px-8 py-6">
      <p v-if="system.hardwareError" class="text-sm text-destructive" role="alert">{{ system.hardwareError }}</p>

      <ChatGptSettings />

      <!-- Hardware -->
      <section aria-labelledby="hw-heading" class="flex flex-col gap-3">
        <h2 id="hw-heading" class="text-sm font-medium">硬體偵測</h2>

        <div v-if="!hw && system.detecting" class="grid gap-3 lg:grid-cols-3">
          <Skeleton v-for="i in 3" :key="i" class="h-28" />
        </div>

        <template v-else-if="hw">
          <div class="grid gap-3 lg:grid-cols-3">
            <Card class="gap-2 py-4">
              <CardHeader class="px-4"><CardTitle class="flex items-center gap-2 text-sm"><Cpu class="size-4" />CPU</CardTitle></CardHeader>
              <CardContent class="px-4 text-sm">
                <p class="selectable">{{ orUnknown(hw.cpu?.name) }}</p>
                <p class="text-muted-foreground">
                  {{ orUnknown(hw.cpu?.cores, (n) => `${n} 核心`) }} / {{ orUnknown(hw.cpu?.logicalProcessors, (n) => `${n} 執行緒`) }}
                </p>
              </CardContent>
            </Card>
            <Card class="gap-2 py-4">
              <CardHeader class="px-4"><CardTitle class="flex items-center gap-2 text-sm"><MemoryStick class="size-4" />記憶體</CardTitle></CardHeader>
              <CardContent class="px-4 text-sm">
                <p>總量 {{ formatBytes(hw.memory?.totalBytes) }}</p>
                <p class="text-muted-foreground">偵測時可用 {{ formatBytes(hw.memory?.availableBytes) }}</p>
              </CardContent>
            </Card>
            <Card class="gap-2 py-4">
              <CardHeader class="px-4"><CardTitle class="flex items-center gap-2 text-sm"><HardDrive class="size-4" />磁碟</CardTitle></CardHeader>
              <CardContent class="px-4 text-sm">
                <p v-for="d in hw.disks" :key="d.root">
                  {{ d.root }} 可用 {{ formatBytes(d.freeBytes) }} <span class="text-muted-foreground">/ {{ formatBytes(d.totalBytes) }}</span>
                </p>
                <p v-if="!hw.disks.length" class="text-muted-foreground">無法偵測</p>
              </CardContent>
            </Card>
          </div>

          <Card class="gap-3 py-4">
            <CardHeader class="px-4">
              <CardTitle class="flex items-center gap-2 text-sm"><MonitorCog class="size-4" />顯示卡</CardTitle>
              <CardDescription v-if="hw.nvidia">
                NVIDIA 驅動 {{ orUnknown(hw.nvidia.driverVersion) }}，驅動支援 CUDA {{ orUnknown(hw.nvidia.cudaDriverVersion) }}
                （這是驅動能力，不代表已安裝 CUDA Toolkit）
              </CardDescription>
            </CardHeader>
            <CardContent class="px-4">
              <p v-if="!hw.gpus.length" class="text-sm text-muted-foreground">未偵測到顯示卡，AI 功能將使用 CPU 運算。</p>
              <ul class="divide-y divide-border">
                <li v-for="g in hw.gpus" :key="g.luid" class="flex flex-wrap items-center gap-x-6 gap-y-1 py-2.5 text-sm">
                  <span class="min-w-64 font-medium selectable">{{ g.name }}</span>
                  <Badge variant="secondary">{{ vendorLabel[g.vendor] }}</Badge>
                  <span class="text-muted-foreground">專用記憶體 {{ formatBytes(g.dedicatedVideoMemory) }}</span>
                  <template v-if="nvidiaFor(g.name)">
                    <span class="text-muted-foreground">架構 {{ orUnknown(nvidiaFor(g.name)?.architecture) }}</span>
                    <span class="text-muted-foreground">CC {{ orUnknown(nvidiaFor(g.name)?.computeCapability) }}</span>
                    <span class="text-muted-foreground">目前可用 {{ formatBytes(nvidiaFor(g.name)?.memoryFree) }}</span>
                  </template>
                  <span class="text-muted-foreground">驅動 {{ orUnknown(g.driverVersion) }}</span>
                  <Badge
                    variant="outline"
                    class="ml-auto"
                    :class="compatibility(g).tone === 'ok' ? 'border-success/50 text-success' : compatibility(g).tone === 'bad' ? 'border-destructive/50 text-destructive' : ''"
                  >{{ compatibility(g).label }}</Badge>
                </li>
              </ul>
            </CardContent>
          </Card>

          <p v-if="hw.errors.length" class="flex items-start gap-2 text-xs text-warning">
            <AlertTriangle class="mt-0.5 size-3.5 shrink-0" />
            <span>部分資訊無法偵測：{{ hw.errors.join("；") }}</span>
          </p>
          <p class="text-xs text-muted-foreground">偵測時間 {{ new Date(hw.detectedAt).toLocaleString("zh-TW") }}，耗時 {{ hw.elapsedMs }} ms</p>
        </template>
      </section>

      <!-- AI engine -->
      <section aria-labelledby="engine-heading" class="flex flex-col gap-3">
        <h2 id="engine-heading" class="text-sm font-medium">AI 引擎</h2>
        <EngineCard />
      </section>

      <!-- Models -->
      <section aria-labelledby="models-heading" class="flex flex-col gap-3">
        <h2 id="models-heading" class="text-sm font-medium">AI 模型</h2>
        <p class="text-sm text-muted-foreground">
          <template v-if="system.verdict.kind === 'gpu'">
            推薦依據：{{ system.verdict.device.name }} 目前可用顯示記憶體 {{ formatBytes(models.freeVram) }}、可用記憶體
            {{ formatBytes(system.usage?.memory?.availableBytes) }}。各階段的模型依序載入、用完即釋放，所以逐一比較。
          </template>
          <template v-else-if="system.verdict.kind === 'cpu'">推薦依據：沒有通過測試的 GPU，模型將在 CPU 上執行。</template>
          <template v-else>請先執行上方的「相容性測試」，才能依這台電腦的實測結果推薦模型。</template>
        </p>
        <p v-if="models.loadError" class="text-sm text-destructive" role="alert">{{ models.loadError }}</p>

        <HfTokenCard />

        <Card v-for="g in groups" :key="g.kind" class="gap-0 py-0">
          <CardHeader class="border-b border-border px-4 py-3">
            <CardTitle class="text-sm">{{ g.title }}</CardTitle>
            <CardDescription>{{ g.description }}</CardDescription>
          </CardHeader>
          <ul class="divide-y divide-border">
            <ModelItem
              v-for="m in g.items"
              :key="m.id"
              :model="m"
              :recommendation="models.recommendations.get(recommendationKey(m.kind, m.language)) ?? null"
            />
          </ul>
          <p v-if="g.kind === 'summary'" class="border-t border-border px-4 py-2.5 text-xs text-muted-foreground">
            <template v-if="system.ollama?.state === 'running'">
              由 Ollama {{ system.ollama.version }} 管理（僅連線本機 127.0.0.1）。
              <template v-if="otherOllama.length">其他已安裝：{{ otherOllama.map((o) => o.name).join("、") }}</template>
            </template>
            <span v-else-if="system.ollama?.state === 'notRunning'" class="text-destructive">{{ system.ollama.message }}</span>
          </p>
        </Card>
      </section>
      <CloudSummaryModels />
    </div>
  </div>
</template>
