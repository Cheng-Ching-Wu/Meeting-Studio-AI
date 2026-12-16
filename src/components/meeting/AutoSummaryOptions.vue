<script setup lang="ts">
// "Summarize when recognition finishes": the model (local Ollama, a cloud
// model with a key, or a ChatGPT plan), template and detail level. A cloud
// model sends the transcript without the per-summary confirmation, so it
// needs the consent first (docs/CLOUD_DEFAULT_PLAN.md 4.4). Used when
// importing audio and when starting recognition of a recording.
import { computed, onMounted, ref, watch } from "vue";
import { toast } from "vue-sonner";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectGroup, SelectItem, SelectLabel, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { inTauri, ipc, IpcError } from "@/lib/ipc";
import { SUMMARY_DETAIL_LABEL } from "@/lib/meetings";
import { useCloudAsrStore } from "@/stores/cloudAsr";
import { useModelsStore } from "@/stores/models";
import type { ChatGptModel, CloudSummaryModel, SummaryDetailLevel, SummaryOptions, SummaryTemplate } from "@/types/backend";

const props = defineProps<{
  disabled?: boolean;
  /** What the option applies to, shown under the switch. */
  scope: string;
}>();
const enabled = defineModel<boolean>({ default: false });

const models = useModelsStore();
const cloudAsr = useCloudAsrStore();

const summaryModel = ref("");
const templates = ref<SummaryTemplate[]>([]);
const templateId = ref("");
const templateError = ref<string | null>(null);
const detail = ref<SummaryDetailLevel>("standard");
async function loadTemplates() {
  templateError.value = null;
  try {
    const list = await ipc.templatesList();
    templates.value = list;
    templateId.value = (list.find((template) => template.isDefault) ?? list[0])?.id ?? "";
  } catch (e) {
    templateError.value = e instanceof IpcError ? e.message : "無法讀取摘要範本";
  }
}
watch(templateId, (id) => {
  const template = templates.value.find((item) => item.id === id);
  if (template) detail.value = template.detailLevel;
});

const cloudModels = ref<CloudSummaryModel[]>([]);
const chatgptModels = ref<ChatGptModel[]>([]);
const consent = ref(false);
async function loadCloud() {
  const [cloud, chatgpt, settings] = await Promise.all([
    ipc.cloudModelsList().catch(() => [] as CloudSummaryModel[]),
    ipc.chatgptModels().catch(() => [] as ChatGptModel[]),
    ipc.settingsGetAll().catch(() => ({}) as Record<string, unknown>),
  ]);
  cloudModels.value = cloud.filter((model) => model.hasKey);
  chatgptModels.value = chatgpt;
  consent.value = settings["cloud_summary.auto_consent"] === true;
}
onMounted(() => {
  if (!inTauri()) return;
  void loadTemplates();
  void loadCloud();
});

const groups = computed(() => [
  { label: "本機 Ollama", models: models.summaryModels.map((m) => ({ id: m.id, name: m.name })) },
  { label: "雲端", models: cloudModels.value.map((m) => ({ id: m.id, name: m.name })) },
  { label: "ChatGPT 方案（實驗功能）", models: chatgptModels.value.map((m) => ({ id: m.id, name: m.name })) },
].filter((group) => group.models.length));
const choices = computed(() => groups.value.flatMap((group) => group.models));
const chosen = computed(() => {
  if (choices.value.some((model) => model.id === summaryModel.value)) return summaryModel.value;
  // Without a local model running, the first cloud choice; in cloud mode, cloud first.
  const local = models.summaryModels.some((m) => m.id === models.defaultSummaryId) ? models.defaultSummaryId : "";
  const cloud = cloudModels.value[0]?.id ?? chatgptModels.value[0]?.id ?? "";
  return (cloudAsr.cloudMode ? cloud || local : local || cloud) || "";
});
const cloudChosen = computed(() => enabled.value && !!chosen.value && !models.summaryModels.some((m) => m.id === chosen.value));
const serviceName = computed(() => {
  const id = chosen.value;
  if (chatgptModels.value.some((m) => m.id === id)) return "ChatGPT";
  return cloudModels.value.find((m) => m.id === id)?.name ?? "雲端模型";
});

/** Why the chosen settings cannot be used yet, or null. */
const problem = computed(() => {
  if (!enabled.value) return null;
  if (!chosen.value) return "自動摘要需要本機 Ollama 模型，或已設定的雲端模型、ChatGPT 方案";
  if (!templateId.value) return templateError.value ?? "正在讀取摘要範本";
  return null;
});

/** What to send with the transcription request; undefined when off. */
function options(): SummaryOptions | undefined {
  return enabled.value ? { modelId: chosen.value, detailLevel: detail.value, templateId: templateId.value || undefined } : undefined;
}

// The consent dialog, answered through a promise.
const consentOpen = ref(false);
let answer: ((agreed: boolean) => void) | null = null;
function settle(agreed: boolean) {
  const resolve = answer;
  answer = null;
  consentOpen.value = false;
  resolve?.(agreed);
}
watch(consentOpen, (open) => {
  if (!open) settle(false);
});
/** Resolves true when nothing needs consent or the user agreed. */
function ensureConsent(): Promise<boolean> {
  if (!cloudChosen.value || consent.value) return Promise.resolve(true);
  consentOpen.value = true;
  return new Promise((resolve) => {
    answer = resolve;
  });
}
async function agree() {
  try {
    await ipc.settingsSet("cloud_summary.auto_consent", true);
  } catch (e) {
    toast.error(e instanceof IpcError ? e.message : "設定沒有儲存");
    return;
  }
  consent.value = true;
  settle(true);
}

defineExpose({ problem, options, ensureConsent });
</script>

<template>
  <section aria-labelledby="auto-summary-title" class="flex flex-col gap-3">
    <div class="flex items-start gap-3">
      <Switch id="auto-summary" v-model="enabled" :disabled="props.disabled" aria-describedby="auto-summary-description" />
      <div>
        <Label id="auto-summary-title" for="auto-summary">辨識完成後自動產生摘要</Label>
        <p id="auto-summary-description" class="mt-1 text-xs text-muted-foreground">
          {{ scope }}<template v-if="cloudChosen">辨識完成後會直接把逐字稿送到 {{ serviceName }} 產生摘要，不再逐次確認。</template>
        </p>
      </div>
    </div>
    <div v-if="enabled && choices.length" class="grid grid-cols-1 gap-4 sm:grid-cols-3">
      <div class="flex flex-col gap-1.5">
        <Label for="auto-summary-model" class="text-xs">摘要模型</Label>
        <Select :model-value="chosen" :disabled="props.disabled" @update:model-value="summaryModel = String($event)">
          <SelectTrigger id="auto-summary-model" class="w-full"><SelectValue /></SelectTrigger>
          <SelectContent>
            <SelectGroup v-for="group in groups" :key="group.label">
              <SelectLabel>{{ group.label }}</SelectLabel>
              <SelectItem v-for="model in group.models" :key="model.id" :value="model.id">{{ model.name }}</SelectItem>
            </SelectGroup>
          </SelectContent>
        </Select>
      </div>
      <div v-if="templates.length" class="flex flex-col gap-1.5">
        <Label for="auto-summary-template" class="text-xs">摘要範本</Label>
        <Select v-model="templateId" :disabled="props.disabled">
          <SelectTrigger id="auto-summary-template" class="w-full"><SelectValue /></SelectTrigger>
          <SelectContent>
            <SelectItem v-for="item in templates" :key="item.id" :value="item.id">{{ item.name }}</SelectItem>
          </SelectContent>
        </Select>
      </div>
      <div class="flex flex-col gap-1.5">
        <Label for="auto-summary-detail" class="text-xs">詳細程度</Label>
        <Select v-model="detail" :disabled="props.disabled">
          <SelectTrigger id="auto-summary-detail" class="w-full"><SelectValue /></SelectTrigger>
          <SelectContent>
            <SelectItem v-for="(label, level) in SUMMARY_DETAIL_LABEL" :key="level" :value="level">{{ label }}</SelectItem>
          </SelectContent>
        </Select>
      </div>
    </div>
    <div v-else-if="enabled" class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
      <span>請在模型管理設定雲端摘要模型或 ChatGPT 方案，或啟動 Ollama 並安裝摘要模型。</span>
      <Button variant="outline" size="sm" :disabled="models.loading" @click="models.refresh(); loadCloud()">重新檢查</Button>
    </div>
    <div v-if="enabled && templateError" class="flex items-center gap-2">
      <p class="text-xs text-destructive" role="alert">{{ templateError }}</p>
      <Button variant="outline" size="sm" @click="loadTemplates">重新讀取範本</Button>
    </div>

    <Dialog v-model:open="consentOpen">
      <DialogContent class="max-w-md">
        <DialogHeader>
          <DialogTitle>自動把逐字稿送去摘要？</DialogTitle>
          <DialogDescription>
            辨識完成後，逐字稿會直接送到 {{ serviceName }} 產生摘要，不會再逐次確認要送出的內容。
          </DialogDescription>
        </DialogHeader>
        <ul class="list-disc space-y-1 pl-5 text-sm text-muted-foreground">
          <li>這個同意之後也適用於其他使用雲端模型的自動摘要。</li>
          <li>不想自動送出的話，請關閉自動摘要，或改選本機 Ollama 模型；之後可在會議頁手動產生摘要。</li>
        </ul>
        <DialogFooter>
          <Button variant="outline" @click="consentOpen = false">取消</Button>
          <Button @click="agree">同意並繼續</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  </section>
</template>
