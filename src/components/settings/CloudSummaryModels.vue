<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import { toast } from "vue-sonner";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { ipc, IpcError } from "@/lib/ipc";
import type { CloudModelChoice, CloudSummaryModel, CloudSummaryModelInput, CloudSummaryProvider } from "@/types/backend";

const ENDPOINTS: Record<CloudSummaryProvider, string> = {
  open_ai: "https://api.openai.com/v1/chat/completions",
  anthropic: "https://api.anthropic.com/v1/messages",
};
const PROVIDERS: Record<CloudSummaryProvider, string> = { open_ai: "OpenAI 相容", anthropic: "Anthropic" };

// Saved or deleted: first-run setup re-checks whether summaries are available.
const emit = defineEmits<{ changed: [] }>();

const models = ref<CloudSummaryModel[]>([]);
const draft = ref<CloudSummaryModelInput | null>(null);
const original = ref<CloudSummaryModel | null>(null);
const key = ref("");
const deleting = ref<CloudSummaryModel | null>(null);
const inProgress = ref<string | null>(null);
const loading = ref(true);
const error = ref<string | null>(null);
const formError = ref<string | null>(null);
const consentStep = ref(false);
// Model picker: the endpoint's model list, or free text when the list is unavailable.
const CUSTOM = "__custom__";
// Summaries rarely need more; a larger default only lengthens worst-case waits.
const OUTPUT_CAP = 16384;
const choices = ref<CloudModelChoice[] | null>(null);
const choicesError = ref<string | null>(null);
const manualModel = ref(false);
const pickerValue = computed(() => {
  const id = draft.value?.model ?? "";
  return choices.value?.some((choice) => choice.id === id) ? id : CUSTOM;
});

const needsConsent = computed(() => draft.value && (
  !original.value || original.value.endpoint !== draft.value.endpoint.trim() || original.value.provider !== draft.value.provider
));

async function refresh() {
  loading.value = true;
  error.value = null;
  try {
    models.value = await ipc.cloudModelsList();
  } catch (e) {
    error.value = e instanceof IpcError ? e.message : "無法讀取雲端模型";
  } finally {
    loading.value = false;
  }
}
onMounted(refresh);

function edit(model?: CloudSummaryModel) {
  original.value = model ?? null;
  key.value = "";
  formError.value = null;
  consentStep.value = false;
  resetChoices();
  draft.value = model
    ? { name: model.name, provider: model.provider, endpoint: model.endpoint, model: model.model, context: model.context, output: model.output }
    : { name: "", provider: "open_ai", endpoint: ENDPOINTS.open_ai, model: "", context: 128000, output: 4096 };
}

function resetChoices() {
  choices.value = null;
  choicesError.value = null;
  manualModel.value = false;
}

async function loadChoices() {
  const model = draft.value;
  if (!model || inProgress.value) return;
  choicesError.value = null;
  inProgress.value = "choices";
  try {
    // An edited model may reuse its saved key, but only for the endpoint it was saved with.
    const list = await ipc.cloudModelChoices(original.value?.id, model.provider, model.endpoint.trim(), key.value || undefined);
    choices.value = list;
    if (!list.length) {
      choicesError.value = "這個端點沒有回傳可用的模型，請直接輸入模型代號";
      manualModel.value = true;
    } else {
      manualModel.value = !!model.model && !list.some((choice) => choice.id === model.model);
    }
  } catch (e) {
    choicesError.value = e instanceof IpcError ? e.message : "無法讀取模型清單，請直接輸入模型代號";
    manualModel.value = true;
  } finally {
    inProgress.value = null;
  }
}

function pickModel(event: Event) {
  const model = draft.value;
  if (!model) return;
  const id = (event.target as HTMLSelectElement).value;
  if (id === CUSTOM) {
    manualModel.value = true;
    return;
  }
  model.model = id;
  const choice = choices.value?.find((item) => item.id === id);
  if (!choice) return;
  if (!model.name.trim()) model.name = choice.name ?? choice.id;
  if (choice.context) model.context = Math.min(Math.max(choice.context, 4096), 2_000_000);
  if (choice.output) model.output = Math.min(choice.output, OUTPUT_CAP, model.context - 2304);
}

function choiceLabel(choice: CloudModelChoice) {
  return choice.name ? `${choice.name}（${choice.id}）` : choice.id;
}

function close() {
  if (inProgress.value) return;
  draft.value = null;
  key.value = "";
}

function setProvider(event: Event) {
  const select = event.target as HTMLSelectElement;
  const model = draft.value;
  if (!model) return;
  const provider = select.value as CloudSummaryProvider;
  model.provider = provider;
  model.endpoint = ENDPOINTS[provider];
  key.value = "";
  resetChoices();
}

async function save(consent = false) {
  if (!draft.value || inProgress.value) return;
  formError.value = null;
  if (needsConsent.value && !consent) {
    consentStep.value = true;
    return;
  }
  inProgress.value = "save";
  try {
    const model = await ipc.cloudModelSave(original.value?.id, draft.value, key.value || undefined, consent);
    models.value = [...models.value.filter((item) => item.id !== model.id), model].sort((a, b) => a.name.localeCompare(b.name));
    draft.value = null;
    toast.success("已儲存雲端模型");
    emit("changed");
  } catch (e) {
    formError.value = e instanceof IpcError ? e.message : "無法儲存雲端模型";
    consentStep.value = false;
  } finally {
    key.value = "";
    inProgress.value = null;
  }
}

async function test(model: CloudSummaryModel) {
  inProgress.value = model.id;
  error.value = null;
  try {
    await ipc.cloudModelTest(model.id);
    toast.success(`${model.name} 連線成功`);
  } catch (e) {
    error.value = e instanceof IpcError ? e.message : "無法完成連線測試";
  } finally {
    inProgress.value = null;
  }
}

async function remove() {
  const model = deleting.value;
  if (!model) return;
  inProgress.value = model.id;
  error.value = null;
  try {
    await ipc.cloudModelDelete(model.id);
    models.value = models.value.filter((item) => item.id !== model.id);
    toast.success("已刪除雲端模型");
    emit("changed");
  } catch (e) {
    error.value = e instanceof IpcError ? e.message : "無法刪除雲端模型";
  } finally {
    deleting.value = null;
    inProgress.value = null;
  }
}
</script>

<template>
  <section aria-labelledby="cloud-models-heading" class="flex flex-col gap-3">
    <header class="flex flex-wrap items-center justify-between gap-2">
      <div>
        <h2 id="cloud-models-heading" class="text-sm font-medium">雲端模型</h2>
        <p class="mt-1 text-xs text-muted-foreground">用於手動產生摘要。每次傳送逐字稿前都會要求確認。</p>
      </div>
      <Button size="sm" variant="outline" :disabled="!!inProgress || loading" @click="edit()">新增雲端模型</Button>
    </header>
    <Card class="gap-0 py-0">
      <CardContent class="px-4">
        <p v-if="loading" class="py-3 text-sm text-muted-foreground" role="status">正在讀取雲端模型…</p>
        <p v-else-if="!models.length && !error" class="py-3 text-sm text-muted-foreground">尚未設定雲端模型。</p>
        <p v-if="error" class="py-3 text-sm text-destructive" role="alert">{{ error }}</p>
        <ul class="divide-y divide-border">
          <li v-for="model in models" :key="model.id" class="flex flex-wrap items-center gap-2 py-3">
            <div class="mr-auto min-w-0">
              <p class="text-sm font-medium">{{ model.name }}</p>
              <p class="text-xs text-muted-foreground">{{ PROVIDERS[model.provider] }} · {{ model.model }} · {{ model.hasKey ? "已設定金鑰" : "無金鑰" }}</p>
            </div>
            <Button variant="outline" size="sm" :disabled="!!inProgress" @click="test(model)">
              {{ inProgress === model.id && !deleting ? "測試中…" : "測試連線" }}
            </Button>
            <Button variant="ghost" size="sm" :disabled="!!inProgress" :aria-label="`編輯 ${model.name}`" @click="edit(model)">編輯</Button>
            <Button variant="ghost" size="sm" :disabled="!!inProgress" :aria-label="`刪除 ${model.name}`" @click="deleting = model">刪除</Button>
          </li>
        </ul>
      </CardContent>
    </Card>

    <Dialog :open="draft !== null" @update:open="(open) => { if (!open) close(); }">
      <DialogContent v-if="draft" class="max-h-[90vh] overflow-y-auto sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{{ consentStep ? "啟用雲端摘要" : original ? "編輯雲端模型" : "新增雲端模型" }}</DialogTitle>
          <DialogDescription v-if="consentStep">
            雲端摘要會把逐字稿文字、講者名稱或代號，以及摘要範本送到 {{ draft.name }}。音訊留在本機。
          </DialogDescription>
          <DialogDescription v-else>API 金鑰存於 Windows 認證管理員。測試連線只會傳送固定測試文字。</DialogDescription>
        </DialogHeader>
        <template v-if="consentStep">
          <p class="break-all text-sm">{{ draft.endpoint }}</p>
          <p class="text-sm text-muted-foreground">服務商可能依其政策保存內容。請先確認你的組織允許傳送這些資料。</p>
          <DialogFooter>
            <Button variant="outline" :disabled="!!inProgress" @click="consentStep = false">返回</Button>
            <Button :disabled="!!inProgress" @click="save(true)">我了解並同意</Button>
          </DialogFooter>
        </template>
        <form v-else class="flex flex-col gap-3" @submit.prevent="save()">
          <label class="flex flex-col gap-1 text-sm">
            服務名稱
            <Input v-model="draft.name" :disabled="!!inProgress" maxlength="120" placeholder="例如公司 Azure" required />
          </label>
          <label class="flex flex-col gap-1 text-sm">
            API 類型
            <select :value="draft.provider" :disabled="!!inProgress" class="h-9 rounded-md border border-input bg-background px-2" @change="setProvider">
              <option v-for="(label, provider) in PROVIDERS" :key="provider" :value="provider">{{ label }}</option>
            </select>
          </label>
          <label class="flex flex-col gap-1 text-sm">
            完整 API 端點網址
            <Input v-model="draft.endpoint" :disabled="!!inProgress" type="url" required @change="resetChoices" />
          </label>
          <label class="flex flex-col gap-1 text-sm">
            API 金鑰
            <Input v-model="key" :disabled="!!inProgress" type="password" autocomplete="new-password" :placeholder="original?.hasKey ? '已設定，留空以保留' : '本機端點可留空'" />
          </label>
          <div class="flex flex-col gap-1 text-sm">
            <label for="cloud-model-id">模型代號</label>
            <div class="flex gap-2">
              <select
                v-if="choices?.length && !manualModel"
                id="cloud-model-id"
                :value="pickerValue"
                :disabled="!!inProgress"
                class="h-9 min-w-0 flex-1 rounded-md border border-input bg-background px-2"
                @change="pickModel"
              >
                <option v-if="pickerValue === CUSTOM" :value="CUSTOM" disabled>請選擇模型</option>
                <option v-for="choice in choices" :key="choice.id" :value="choice.id">{{ choiceLabel(choice) }}</option>
                <option :value="CUSTOM">其他（自行輸入）…</option>
              </select>
              <Input v-else id="cloud-model-id" v-model="draft.model" class="min-w-0 flex-1" :disabled="!!inProgress" maxlength="120" required />
              <Button type="button" variant="outline" :disabled="!!inProgress || !draft.endpoint.trim()" @click="loadChoices">
                {{ inProgress === "choices" ? "讀取中…" : choices ? "重新讀取" : "讀取清單" }}
              </Button>
            </div>
            <p v-if="choicesError" class="text-xs text-muted-foreground" role="status">{{ choicesError }}</p>
            <p v-else-if="!choices" class="text-xs text-muted-foreground">填好端點與金鑰後可讀取清單；也可以直接輸入。</p>
            <p v-else-if="!manualModel && draft.provider === 'anthropic'" class="text-xs text-muted-foreground">選擇後會自動帶入上下文長度與輸出上限。</p>
          </div>
          <div class="grid grid-cols-2 gap-3">
            <label class="flex flex-col gap-1 text-sm">
              上下文長度（tokens）
              <Input v-model.number="draft.context" :disabled="!!inProgress" type="number" min="4096" max="2000000" required />
            </label>
            <label class="flex flex-col gap-1 text-sm">
              輸出上限（tokens）
              <Input v-model.number="draft.output" :disabled="!!inProgress" type="number" min="256" max="128000" required />
            </label>
          </div>
          <p v-if="formError" role="alert" class="text-sm text-destructive">{{ formError }}</p>
          <DialogFooter>
            <Button variant="outline" type="button" :disabled="!!inProgress" @click="close">取消</Button>
            <Button type="submit" :disabled="!!inProgress">{{ needsConsent ? "繼續" : "儲存" }}</Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>

    <Dialog :open="deleting !== null" @update:open="(open) => { if (!open && !inProgress) deleting = null; }">
      <DialogContent v-if="deleting">
        <DialogHeader>
          <DialogTitle>刪除 {{ deleting.name }}？</DialogTitle>
          <DialogDescription>會移除這個模型的設定與 API 金鑰。既有摘要仍可查看。</DialogDescription>
        </DialogHeader>
        <DialogFooter>
          <Button variant="outline" :disabled="!!inProgress" @click="deleting = null">取消</Button>
          <Button variant="destructive" :disabled="!!inProgress" @click="remove">刪除</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  </section>
</template>
