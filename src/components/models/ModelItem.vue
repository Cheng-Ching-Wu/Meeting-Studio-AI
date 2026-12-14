<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { AlertCircle, CheckCircle2, Download, FlaskConical, Pause, Play, ShieldCheck, Star, Trash2 } from "@lucide/vue";
import ExternalLink from "@/components/patterns/ExternalLink.vue";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Progress } from "@/components/ui/progress";
import { formatBytes } from "@/lib/format";
import { ipc, IpcError } from "@/lib/ipc";
import { isActive, STATUS_LABEL } from "@/lib/jobs";
import type { Recommendation } from "@/lib/recommend";
import { useModelsStore } from "@/stores/models";
import { useJobsStore } from "@/stores/jobs";
import { useSystemStore } from "@/stores/system";
import type { ModelView } from "@/types/backend";

const props = defineProps<{ model: ModelView; recommendation: Recommendation | null }>();

const store = useModelsStore();
const system = useSystemStore();
const jobs = useJobsStore();
const confirmingDelete = ref(false);
const startingGenerationTest = ref(false);
const cancellingGenerationTest = ref(false);
const generationTestError = ref<string | null>(null);

const m = computed(() => props.model);
const busy = computed(() => store.busy[m.value.id] ?? null);
const live = computed(() => store.progress[m.value.id] ?? null);
const recommended = computed(() => props.recommendation?.id === m.value.id);
const canTestGpu = computed(() => system.verdict.kind === "gpu");
const generationTest = computed(() => jobs.jobs.find((job) =>
  job.kind === "summarize" && !job.meetingId && !job.isPreview && job.modelId === m.value.id,
));
const generationTestActive = computed(() => Boolean(generationTest.value && isActive(generationTest.value)));
watch(generationTestActive, (active) => {
  if (!active) cancellingGenerationTest.value = false;
});

const progress = computed(() => {
  const total = live.value?.totalBytes ?? m.value.sizeBytes ?? 0;
  const done = live.value?.downloadedBytes ?? m.value.downloadedBytes ?? 0;
  return { done, total, pct: total > 0 ? Math.min(100, (done / total) * 100) : 0 };
});

const eta = computed(() => {
  const p = live.value;
  if (!p || p.bytesPerSec <= 0) return null;
  const secs = (p.totalBytes - p.downloadedBytes) / p.bytesPerSec;
  return secs < 60 ? `約 ${Math.ceil(secs)} 秒` : `約 ${Math.ceil(secs / 60)} 分鐘`;
});

const sizeLabel = computed(() => (m.value.sizeBytes ? formatBytes(m.value.sizeBytes) : null));

async function testGeneration() {
  startingGenerationTest.value = true;
  generationTestError.value = null;
  try {
    await ipc.ollamaGenerationTest(m.value.id);
    await jobs.refresh();
  } catch (error) {
    generationTestError.value = error instanceof IpcError ? error.message : "無法啟動摘要生成測試";
  } finally {
    startingGenerationTest.value = false;
  }
}

async function cancelGenerationTest() {
  const job = generationTest.value;
  if (!job || !isActive(job)) return;

  cancellingGenerationTest.value = true;
  generationTestError.value = null;
  try {
    await ipc.jobCancel(job.id);
    await jobs.refresh();
  } catch (error) {
    cancellingGenerationTest.value = false;
    generationTestError.value = error instanceof IpcError ? error.message : "無法取消摘要生成測試";
  }
}

function remove() {
  if (!confirmingDelete.value) {
    confirmingDelete.value = true;
    setTimeout(() => (confirmingDelete.value = false), 4000);
    return;
  }
  confirmingDelete.value = false;
  store.remove(m.value);
}
</script>

<template>
  <li class="flex flex-col gap-2 px-4 py-3" :aria-busy="!!busy || m.status === 'downloading'">
    <div class="flex flex-wrap items-center gap-2">
      <span class="font-medium selectable">{{ m.name }}</span>
      <Badge v-if="recommended" class="bg-primary/15 text-primary" variant="secondary">
        推薦{{ recommendation?.device === "cuda" ? "（GPU）" : "（CPU）" }}
      </Badge>
      <Badge v-if="m.isDefault" variant="outline" class="gap-1"><Star class="size-3" />預設</Badge>
      <Badge v-if="m.gated" variant="outline">需要 Token</Badge>

      <div class="ml-auto flex flex-wrap items-center gap-1.5">
        <template v-if="m.status === 'notDownloaded' || m.status === 'error'">
          <Button size="sm" :disabled="!!busy" @click="store.download(m)">
            <Download class="size-4" />{{ m.status === "error" && m.downloadedBytes ? "重試" : "下載" }}
          </Button>
        </template>
        <Button v-else-if="m.status === 'downloading'" size="sm" variant="outline" :disabled="!!busy" @click="store.cancel(m)">
          <Pause class="size-4" />{{ m.provider === "ollama" ? "停止" : "暫停" }}
        </Button>
        <Button v-else-if="m.status === 'paused'" size="sm" :disabled="!!busy" @click="store.download(m)">
          <Play class="size-4" />繼續下載
        </Button>

        <Button
          v-if="generationTestActive"
          size="sm"
          variant="outline"
          :disabled="cancellingGenerationTest"
          @click="cancelGenerationTest"
        >
          {{ cancellingGenerationTest ? "取消中…" : "取消摘要生成測試" }}
        </Button>

        <template v-if="m.status === 'ready'">
          <Button
            v-if="m.kind === 'summary' && m.provider === 'ollama'"
            size="sm"
            variant="outline"
            :disabled="!!busy || startingGenerationTest || generationTestActive"
            @click="testGeneration"
          >
            <FlaskConical class="size-4" />摘要生成測試
          </Button>
          <template v-if="m.provider === 'huggingface'">
            <Button v-if="canTestGpu" size="sm" variant="outline" :disabled="!!busy" @click="store.loadTest(m, 'cuda')">
              <FlaskConical class="size-4" />GPU 載入測試
            </Button>
            <Button size="sm" variant="outline" :disabled="!!busy" @click="store.loadTest(m, 'cpu')">
              <FlaskConical class="size-4" />CPU 載入測試
            </Button>
            <Button size="sm" variant="ghost" :disabled="!!busy" @click="store.verify(m)">
              <ShieldCheck class="size-4" />校驗
            </Button>
          </template>
          <Button v-if="!m.isDefault" size="sm" variant="ghost" :disabled="!!busy" @click="store.setDefault(m)">
            <Star class="size-4" />設為預設
          </Button>
        </template>

        <Button
          v-if="['ready', 'paused', 'error'].includes(m.status)"
          size="sm"
          :variant="confirmingDelete ? 'destructive' : 'ghost'"
          :disabled="!!busy"
          :aria-label="confirmingDelete ? `確定刪除 ${m.name}` : `刪除 ${m.name}`"
          @click="remove"
        >
          <Trash2 class="size-4" />{{ confirmingDelete ? "確定刪除？" : "" }}
        </Button>
      </div>
    </div>

    <p class="text-sm text-muted-foreground">{{ m.description }}</p>

    <p class="flex flex-wrap gap-x-4 gap-y-1 text-xs text-muted-foreground">
      <span v-if="sizeLabel">大小 {{ sizeLabel }}</span>
      <span>
        需求：顯示記憶體 {{ formatBytes(m.requirements.vramBytes) }}、記憶體 {{ formatBytes(m.requirements.ramBytes) }}
        {{ m.requirements.measured ? "（Phase 0 實測）" : "（估計值，尚未實測）" }}
      </span>
      <span>授權 {{ m.license }}</span>
      <ExternalLink v-if="m.pageUrl" :href="m.pageUrl">{{ m.source }}</ExternalLink>
      <span v-else>{{ m.source }}</span>
      <span v-if="m.revision" class="selectable">版本 {{ m.revision.slice(0, 8) }}</span>
    </p>

    <p v-if="recommended && recommendation" class="text-xs text-primary">推薦原因：{{ recommendation.reason }}</p>

    <!-- Status -->
    <div v-if="m.status === 'downloading' || m.status === 'paused'" class="flex flex-col gap-1">
      <Progress :model-value="progress.pct" class="h-1.5" :aria-label="`${m.name} 下載進度`" />
      <p class="text-xs text-muted-foreground">
        <template v-if="m.status === 'paused'">已暫停，</template>
        {{ formatBytes(progress.done) }} / {{ progress.total ? formatBytes(progress.total) : "計算中" }}
        <template v-if="live && m.status === 'downloading'">
          · {{ formatBytes(live.bytesPerSec) }}/秒<template v-if="eta"> · 剩餘{{ eta }}</template>
        </template>
        <template v-else-if="m.status === 'downloading'"> · 正在取得檔案清單…</template>
      </p>
    </div>
    <p v-else-if="m.status === 'unavailable'" class="text-xs text-warning">Ollama 未啟動，無法確認是否已安裝。</p>
    <p v-if="busy" class="text-xs text-muted-foreground" role="status">{{ busy }}中…</p>
    <p v-if="generationTestError" class="text-xs text-destructive" role="alert">{{ generationTestError }}</p>
    <p v-else-if="generationTest" class="text-xs text-muted-foreground" role="status">
      摘要生成測試：{{ STATUS_LABEL[generationTest.status] }}
      <span v-if="generationTest.status === 'failed' && generationTest.errorMessage" class="text-destructive">
        · {{ generationTest.errorMessage }}
      </span>
    </p>

    <div v-if="m.status === 'error' && m.lastError" class="flex items-start gap-2 text-sm text-destructive" role="alert">
      <AlertCircle class="mt-0.5 size-4 shrink-0" />
      <span>
        {{ m.lastError.message }}
        <ExternalLink v-if="m.lastError.code === 'HF_TERMS_NOT_ACCEPTED' && m.pageUrl" :href="m.pageUrl">開啟模型頁面</ExternalLink>
      </span>
    </div>

    <p v-if="m.status === 'ready' && m.loadTest" class="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
      <CheckCircle2 class="size-3.5 text-success" aria-hidden="true" />
      <span class="text-success">載入測試通過（{{ m.loadTest.device === "cuda" ? m.loadTest.deviceName ?? "GPU" : "CPU" }}）</span>
      <span>載入 {{ (m.loadTest.loadMs / 1000).toFixed(1) }} 秒</span>
      <span>執行 {{ m.loadTest.audioSeconds }} 秒測試音訊 {{ (m.loadTest.runMs / 1000).toFixed(1) }} 秒</span>
      <span v-if="m.loadTest.vramUsedBytes !== null">
        測試時佔用顯示記憶體 {{ formatBytes(m.loadTest.vramUsedBytes) }}（長會議會更多）
      </span>
      <span>{{ new Date(m.loadTest.testedAt).toLocaleString("zh-TW") }}</span>
    </p>
  </li>
</template>
