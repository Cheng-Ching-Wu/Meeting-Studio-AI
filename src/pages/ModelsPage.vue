<script setup lang="ts">
import { computed, onMounted } from "vue";
import { AlertTriangle, Cpu, HardDrive, MemoryStick, MonitorCog, RefreshCw, Server } from "@lucide/vue";
import PageHeader from "@/components/patterns/PageHeader.vue";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Skeleton } from "@/components/ui/skeleton";
import { useSystemStore } from "@/stores/system";
import { formatBytes, orUnknown } from "@/lib/format";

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

onMounted(() => {
  if (!system.ollama) system.refreshOllama();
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
                  <Badge variant="outline" class="ml-auto">推論相容性：尚未測試</Badge>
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

      <!-- Models -->
      <section aria-labelledby="models-heading" class="flex flex-col gap-3">
        <h2 id="models-heading" class="text-sm font-medium">AI 模型</h2>

        <Card class="gap-2 py-4">
          <CardHeader class="px-4">
            <CardTitle class="text-sm">語音辨識、講者分離、對齊</CardTitle>
            <CardDescription>AI 引擎尚未設定。模型下載、完整性驗證與載入測試將於引擎設定完成後提供。</CardDescription>
          </CardHeader>
        </Card>

        <Card class="gap-3 py-4">
          <CardHeader class="px-4">
            <CardTitle class="flex items-center gap-2 text-sm"><Server class="size-4" />摘要模型（Ollama）</CardTitle>
            <CardDescription v-if="system.ollama?.state === 'running'">Ollama {{ system.ollama.version }}，僅連線本機 127.0.0.1</CardDescription>
            <CardDescription v-else-if="system.ollama?.state === 'notRunning'" class="text-destructive">{{ system.ollama.message }}</CardDescription>
          </CardHeader>
          <CardContent v-if="system.ollama?.state === 'running'" class="px-4">
            <p v-if="!system.ollama.models.length" class="text-sm text-muted-foreground">尚未安裝任何模型。</p>
            <ul class="divide-y divide-border">
              <li v-for="m in system.ollama.models" :key="m.name" class="flex items-center gap-6 py-2.5 text-sm">
                <span class="min-w-40 font-medium selectable">{{ m.name }}</span>
                <span class="text-muted-foreground">{{ formatBytes(m.size) }}</span>
                <span class="text-muted-foreground">{{ orUnknown(m.details?.parameterSize) }}</span>
                <span class="text-muted-foreground">{{ orUnknown(m.details?.quantizationLevel) }}</span>
              </li>
            </ul>
          </CardContent>
        </Card>
      </section>
    </div>
  </div>
</template>
