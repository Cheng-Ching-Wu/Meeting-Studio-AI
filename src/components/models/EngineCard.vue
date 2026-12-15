<script setup lang="ts">
// The local AI engine and its compatibility probe: shared by the Models
// page and first-run setup.
import { computed } from "vue";
import { CheckCircle2, Download, FlaskConical, RotateCcw, Sparkles, X, XCircle } from "@lucide/vue";
import { Button } from "@/components/ui/button";
import { Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Progress } from "@/components/ui/progress";
import { Skeleton } from "@/components/ui/skeleton";
import { useSystemStore } from "@/stores/system";
import { formatBytes, orUnknown } from "@/lib/format";
import { gpuUsable } from "@/lib/engine";

const system = useSystemStore();
const engine = computed(() => system.engine);
const probe = computed(() => system.probe);
const engineBusy = computed(() => engine.value?.state === "starting" || system.restartingEngine);

// First-run installation (installed app only; a development build uses its own venv).
const setup = computed(() => system.engineSetup);
const setupRunning = computed(() => setup.value?.state === "running");
const showSetup = computed(
  () =>
    setupRunning.value ||
    setup.value?.state === "failed" ||
    (setup.value?.state === "idle" && setup.value.available && engine.value?.state === "notInstalled"),
);
const STAGES: Record<string, string> = { prepare: "準備中", download: "下載並安裝", verify: "檢查安裝結果" };
const setupProgress = computed(() => {
  const s = setup.value;
  if (s?.state !== "running") return null;
  return {
    stage: STAGES[s.stage] ?? s.stage,
    pct: Math.min(99, (s.bytes / s.expectedBytes) * 100),
    text: `${formatBytes(s.bytes)} / 約 ${formatBytes(s.expectedBytes)}`,
  };
});
</script>

<template>
<Card class="gap-3 py-4">
  <CardHeader class="px-4">
    <CardTitle class="flex items-center gap-2 text-sm"><Sparkles class="size-4" />本機推論引擎</CardTitle>
    <CardDescription>
      <template v-if="!engine">檢查中…</template>
      <template v-else-if="engine.state === 'ready'">
        <span class="text-success">就緒</span>　引擎 {{ engine.info.engineVersion }}，Python {{ engine.info.python }}，PyTorch {{ orUnknown(engine.info.packages.torch) }}，CTranslate2 {{ orUnknown(engine.info.packages.ctranslate2) }}
      </template>
      <template v-else-if="engine.state === 'starting'">啟動中…</template>
      <template v-else-if="engine.state === 'stopped'"><span class="text-warning">已停止</span></template>
      <span v-else class="text-destructive" role="alert">{{ engine.message }}</span>
    </CardDescription>
    <CardAction class="flex gap-2">
      <Button
        v-if="engine && engine.state !== 'notInstalled'"
        variant="outline"
        size="sm"
        :disabled="engineBusy || system.probing"
        @click="system.restartEngine()"
      >
        <RotateCcw class="size-4" :class="engineBusy && 'animate-spin'" />重新啟動
      </Button>
      <Button size="sm" :disabled="engine?.state !== 'ready' || system.probing" @click="system.runProbe()">
        <FlaskConical class="size-4" />{{ system.probing ? "測試中…" : "執行相容性測試" }}
      </Button>
    </CardAction>
  </CardHeader>

  <CardContent class="flex flex-col gap-3 px-4 text-sm">
    <div v-if="showSetup" class="flex flex-col gap-2 rounded-md border border-border p-3">
      <p class="font-medium">安裝 AI 引擎</p>
      <p class="text-muted-foreground">
        第一次使用需要下載 Python 與語音辨識元件（下載約 3–4 GB，安裝後約 8 GB，需 10 GB 可用空間）。
        只會連線到 Python 套件來源；中斷或取消後再按一次會從中斷處繼續。
      </p>
      <template v-if="setupProgress">
        <div class="flex items-center justify-between text-xs text-muted-foreground">
          <span>{{ setupProgress.stage }}…</span><span>{{ setupProgress.text }}</span>
        </div>
        <Progress :model-value="setupProgress.pct" class="h-1.5" aria-label="AI 引擎安裝進度" />
      </template>
      <p v-if="setup?.state === 'failed'" class="text-destructive" role="alert">{{ setup.message }}</p>
      <div class="flex gap-2">
        <Button v-if="!setupRunning" size="sm" @click="system.startEngineSetup()">
          <Download class="size-4" />{{ setup?.state === "failed" ? "重試" : "安裝 AI 引擎" }}
        </Button>
        <Button v-else variant="outline" size="sm" @click="system.cancelEngineSetup()"><X class="size-4" />取消</Button>
      </div>
    </div>

    <p class="text-muted-foreground">
      相容性測試會在每個裝置上實際執行運算並比對結果，第一次需要數秒到一分鐘載入 PyTorch。測試不會連線網路。
    </p>
    <p v-if="system.probeError" class="text-destructive" role="alert">{{ system.probeError }}</p>
    <p v-if="system.probeStale" class="text-warning" role="status">
      顯示卡和上次測試時不同，下面是舊的結果，不會用來決定運算裝置。請重新執行相容性測試。
    </p>
    <Skeleton v-if="system.probing && !probe" class="h-20" />

    <template v-if="probe">
      <ul class="divide-y divide-border rounded-md border border-border">
        <li v-for="d in probe.cudaDevices" :key="d.index" class="flex flex-wrap items-center gap-x-6 gap-y-1 px-3 py-2.5">
          <component
            :is="gpuUsable(probe, d) ? CheckCircle2 : XCircle"
            class="size-4 shrink-0"
            :class="gpuUsable(probe, d) ? 'text-success' : 'text-destructive'"
            aria-hidden="true"
          />
          <span class="min-w-56 font-medium selectable">{{ d.name }}</span>
          <span class="text-muted-foreground">CUDA {{ gpuUsable(probe, d) ? "可用" : "無法使用" }}</span>
          <span class="text-muted-foreground">CC {{ d.computeCapability }}</span>
          <span class="text-muted-foreground">可用 {{ formatBytes(d.freeMemory) }} / {{ formatBytes(d.totalMemory) }}</span>
          <span v-if="d.matmul.ok" class="text-muted-foreground">驗算誤差 {{ d.matmul.maxAbsError?.toFixed(3) }}（{{ d.matmul.dtype }}）</span>
          <span v-else class="text-destructive">運算測試失敗{{ d.matmul.error ? `（${d.matmul.error}）` : "" }}</span>
          <span v-if="probe.ctranslate2.cudaComputeTypes[d.index]" class="w-full pl-10 text-xs text-muted-foreground">
            語音辨識可用精度：{{ probe.ctranslate2.cudaComputeTypes[d.index]!.join("、") }}
          </span>
        </li>
        <li class="flex flex-wrap items-center gap-x-6 gap-y-1 px-3 py-2.5">
          <component
            :is="probe.cpu.matmul.ok ? CheckCircle2 : XCircle"
            class="size-4 shrink-0"
            :class="probe.cpu.matmul.ok ? 'text-success' : 'text-destructive'"
            aria-hidden="true"
          />
          <span class="min-w-56 font-medium">CPU</span>
          <span class="text-muted-foreground">{{ probe.cpu.matmul.ok ? "可用" : "運算測試失敗" }}</span>
          <span class="text-muted-foreground">{{ probe.cpu.threads }} 執行緒</span>
          <span class="w-full pl-10 text-xs text-muted-foreground">語音辨識可用精度：{{ probe.ctranslate2.cpuComputeTypes.join("、") || "無法偵測" }}</span>
        </li>
      </ul>
      <p v-if="!probe.torch.cudaAvailable" class="text-muted-foreground">
        未偵測到可用的 CUDA 裝置，AI 處理將使用 CPU（速度較慢，2 小時會議約需 35 分鐘以上）。
      </p>
      <p v-if="probe.ctranslate2.error" class="text-warning">語音辨識元件檢查失敗（{{ probe.ctranslate2.error }}）</p>
      <p class="text-xs text-muted-foreground">
        PyTorch {{ probe.torch.version }}（CUDA {{ orUnknown(probe.torch.cudaBuild) }}），
        測試時間 {{ probe.probedAt ? new Date(probe.probedAt).toLocaleString("zh-TW") : "無法偵測" }}，
        耗時 {{ (probe.timings.totalMs / 1000).toFixed(1) }} 秒（載入 PyTorch {{ (probe.timings.importTorchMs / 1000).toFixed(1) }} 秒）
      </p>
    </template>
  </CardContent>
</Card>
</template>
