<script setup lang="ts">
// The cloud transcription provider: which one, what it offers and costs, and
// its API key. Used in first-run setup and on the Settings page.
import { computed, ref, watch } from "vue";
import { toast } from "vue-sonner";
import ExternalLink from "@/components/patterns/ExternalLink.vue";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { IpcError, ipc } from "@/lib/ipc";
import { estimateUsd, formatUsd, useCloudAsrStore } from "@/stores/cloudAsr";

const cloud = useCloudAsrStore();
const provider = computed(() => cloud.provider);
const key = ref("");
const busy = ref(false);
const hourly = computed(() => (provider.value ? estimateUsd(provider.value, 3_600_000, false) : null));

// Where each provider issues keys, and what it offers.
const KEY_PAGES: Record<string, string> = {
  assemblyai: "https://www.assemblyai.com/dashboard/api-keys",
  deepgram: "https://console.deepgram.com/",
  elevenlabs: "https://elevenlabs.io/app/settings/api-keys",
  gemini: "https://aistudio.google.com/apikey",
};
const DESCRIPTIONS: Record<string, string> = {
  assemblyai: "支援講者分離與逐字時間，含台灣華語。註冊後在 Dashboard 的 API Keys 建立金鑰。",
  deepgram: "Nova-3 模型，支援講者分離與逐字時間，速度快；中英夾雜會用多語模式（價格較高）。註冊後在 Console 的 API Keys 建立金鑰。",
  elevenlabs: "Scribe 模型，支援講者分離（最多 32 位）與逐字時間；辨識完成後會要求服務刪除逐字稿。註冊後在設定的 API Keys 建立金鑰。",
  gemini:
    "Gemini Transcribe 1，支援講者分離（最多 8 位）與逐字時間。分講者每次只能處理 15 分鐘，較長的會議會分段送出，每段多送前一段最後 1 分鐘來對應講者（費用約多 7%）；辨識前指定講者人數可以減少多分出來的講者，仍分錯時可在會議頁合併。注意：金鑰所屬的 Google 專案沒有啟用付費時是免費方案，Google 可能用你的錄音改進產品；啟用付費後不會。在 Google AI Studio 的 API Keys 建立金鑰。",
  openai_compat:
    "任何提供 OpenAI /audio/transcriptions 介面的服務：OpenAI、Groq，或自己架的 Whisper 伺服器。沒有講者分離，整份逐字稿只有一位講者。",
};

const keyPage = computed(() => (provider.value ? KEY_PAGES[provider.value.id] : undefined));

function choose(id: unknown) {
  const value = String(id);
  if (value === cloud.status?.provider) return;
  void run(() => cloud.setProvider(value), "已切換服務商", "服務商沒有切換");
}

// OpenAI-compatible endpoint settings.
const compat = ref({ endpoint: "", model: "", maxMb: "25", perHour: "" });
watch(
  () => cloud.status?.compat,
  (c) => {
    compat.value = c
      ? { endpoint: c.endpoint, model: c.model, maxMb: String(c.maxMb), perHour: c.perHour === null ? "" : String(c.perHour) }
      : { endpoint: "https://api.openai.com/v1", model: "", maxMb: "25", perHour: "" };
  },
  { immediate: true },
);
const compatSaved = computed(() => !!cloud.status?.compat);

function saveCompat() {
  const c = compat.value;
  const maxMb = Number(c.maxMb);
  const perHour = c.perHour.trim() === "" ? null : Number(c.perHour);
  if (!Number.isInteger(maxMb) || (perHour !== null && Number.isNaN(perHour))) {
    toast.error("上傳上限要是整數，每小時價格要是數字");
    return;
  }
  void run(
    () => cloud.setCompat({ endpoint: c.endpoint.trim(), model: c.model.trim(), maxMb, perHour }),
    "端點設定已儲存",
    "端點設定沒有儲存",
  );
}

async function run(action: () => Promise<void>, done: string, failed: string) {
  busy.value = true;
  try {
    await action();
    toast.success(done);
  } catch (e) {
    toast.error(e instanceof IpcError ? e.message : failed);
  } finally {
    busy.value = false;
  }
}

function saveKey() {
  const p = provider.value;
  if (!p || !key.value.trim()) return;
  void run(
    async () => {
      await cloud.setKey(p.id, key.value);
      key.value = "";
    },
    "金鑰已驗證並儲存",
    "金鑰沒有儲存",
  );
}

function test() {
  const p = provider.value;
  if (p) void run(() => ipc.cloudAsrTest(p.id), "連線正常", "連線測試失敗");
}

function removeKey() {
  const p = provider.value;
  if (p) void run(() => cloud.deleteKey(p.id), "金鑰已刪除", "金鑰沒有刪除");
}
</script>

<template>
  <div v-if="provider" class="flex flex-col gap-3 rounded-md border border-border p-3 text-sm">
    <div class="flex flex-col gap-1.5">
      <Label for="cloud-asr-provider" class="text-xs">語音辨識服務</Label>
      <Select :model-value="provider.id" :disabled="busy" @update:model-value="choose">
        <SelectTrigger id="cloud-asr-provider" class="w-full sm:w-72"><SelectValue /></SelectTrigger>
        <SelectContent>
          <SelectItem v-for="item in cloud.status?.providers ?? []" :key="item.id" :value="item.id">
            {{ item.name }}{{ item.id === "assemblyai" ? "（推薦）" : "" }}{{ item.hasKey ? "・已設定" : "" }}
          </SelectItem>
        </SelectContent>
      </Select>
    </div>

    <p class="text-xs text-muted-foreground">
      {{ DESCRIPTIONS[provider.id] }}
      <template v-if="keyPage"><ExternalLink :href="keyPage">取得金鑰</ExternalLink>。</template>
      金鑰只存在 Windows 認證管理員。
      <template v-if="provider.price.keytermsPerHour > 0">
        字典的關鍵詞會一起送出（每小時另加約 ${{ provider.price.keytermsPerHour.toFixed(2) }}）。
      </template>
      <template v-else-if="provider.id === 'openai_compat'">字典詞彙會當作提示詞送出。</template>
    </p>
    <p class="text-xs text-muted-foreground">
      <template v-if="hourly !== null">
        每小時音訊約 {{ formatUsd(hourly) }}（{{ provider.diarization ? "含講者分離；" : "" }}預估，以服務商帳單為準，價格資料
        {{ provider.price.asOf }}）
      </template>
      <template v-else>沒有填每小時價格，只會顯示音訊長度，不顯示預估費用。</template>
    </p>

    <form v-if="provider.id === 'openai_compat'" class="grid grid-cols-1 gap-3 sm:grid-cols-2" @submit.prevent="saveCompat">
      <div class="flex flex-col gap-1.5 sm:col-span-2">
        <Label for="compat-endpoint" class="text-xs">API 位址</Label>
        <Input id="compat-endpoint" v-model="compat.endpoint" placeholder="https://api.openai.com/v1" :disabled="busy" />
        <p class="text-xs text-muted-foreground">要用 https；只有本機伺服器（localhost、127.0.0.1）可以用 http。</p>
      </div>
      <div class="flex flex-col gap-1.5">
        <Label for="compat-model" class="text-xs">模型名稱</Label>
        <Input id="compat-model" v-model="compat.model" placeholder="whisper-large-v3" :disabled="busy" />
      </div>
      <div class="flex flex-col gap-1.5">
        <Label for="compat-max" class="text-xs">單次上傳上限（MB）</Label>
        <Input id="compat-max" v-model="compat.maxMb" inputmode="numeric" :disabled="busy" />
      </div>
      <div class="flex flex-col gap-1.5">
        <Label for="compat-price" class="text-xs">每小時價格（美元，選填）</Label>
        <Input id="compat-price" v-model="compat.perHour" inputmode="decimal" placeholder="例如 0.111" :disabled="busy" />
      </div>
      <div class="flex items-end">
        <Button type="submit" size="sm" variant="outline" :disabled="busy || !compat.endpoint.trim() || !compat.model.trim()">
          儲存端點設定
        </Button>
      </div>
      <p class="text-xs text-muted-foreground sm:col-span-2">
        超過上傳上限的錄音會切成幾段依序送出。本機伺服器不需要金鑰時，金鑰欄隨便填一個字即可。
      </p>
    </form>

    <template v-if="provider.id !== 'openai_compat' || compatSaved">
      <p v-if="provider.hasKey" class="text-success" role="status">已設定金鑰</p>
      <form class="flex gap-2" @submit.prevent="saveKey">
        <Input
          v-model="key"
          type="password"
          autocomplete="off"
          :placeholder="provider.hasKey ? '輸入新金鑰以取代' : 'API 金鑰'"
          :aria-label="`${provider.name} API 金鑰`"
          :disabled="busy"
        />
        <Button type="submit" size="sm" :disabled="busy || !key.trim()">驗證並儲存</Button>
      </form>
      <div v-if="provider.hasKey" class="flex gap-2">
        <Button variant="outline" size="sm" :disabled="busy" @click="test">測試連線</Button>
        <Button variant="outline" size="sm" :disabled="busy" @click="removeKey">刪除金鑰</Button>
      </div>
    </template>
    <p v-else class="text-xs text-muted-foreground">先儲存端點設定，再輸入金鑰。</p>
  </div>
</template>
