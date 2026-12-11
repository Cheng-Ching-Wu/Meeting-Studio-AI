<script setup lang="ts">
import { ref } from "vue";
import { KeyRound, ShieldCheck } from "@lucide/vue";
import { toast } from "vue-sonner";
import ExternalLink from "@/components/patterns/ExternalLink.vue";
import { Button } from "@/components/ui/button";
import { Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { IpcError } from "@/lib/ipc";
import { useModelsStore } from "@/stores/models";

const store = useModelsStore();
const token = ref("");
const editing = ref(false);
const saving = ref(false);
const error = ref<string | null>(null);

async function save() {
  saving.value = true;
  error.value = null;
  try {
    const name = await store.saveToken(token.value);
    toast.success(`已驗證並儲存 Token（帳號 ${name}）`);
    editing.value = false;
  } catch (e) {
    error.value = e instanceof IpcError ? e.message : "儲存失敗";
  } finally {
    // Do not keep the secret in page state longer than needed.
    token.value = "";
    saving.value = false;
  }
}

async function remove() {
  try {
    await store.deleteToken();
    toast.success("已移除 Token");
  } catch (e) {
    toast.error(e instanceof IpcError ? e.message : "移除失敗");
  }
}
</script>

<template>
  <Card class="gap-3 py-4">
    <CardHeader class="px-4">
      <CardTitle class="flex items-center gap-2 text-sm"><KeyRound class="size-4" />Hugging Face Token</CardTitle>
      <CardDescription>
        只有講者分離模型需要。Token 會先向 Hugging Face 驗證，再存入 Windows 認證管理員，不會寫入資料庫或記錄檔，也只會傳送給 huggingface.co。
      </CardDescription>
      <CardAction v-if="store.tokenConfigured && !editing" class="flex gap-2">
        <Button variant="outline" size="sm" @click="editing = true">更換</Button>
        <Button variant="ghost" size="sm" @click="remove">移除</Button>
      </CardAction>
    </CardHeader>
    <CardContent class="flex flex-col gap-3 px-4 text-sm">
      <p v-if="store.tokenConfigured && !editing" class="flex items-center gap-2 text-success">
        <ShieldCheck class="size-4" />已設定
      </p>
      <template v-else>
        <ol class="list-decimal space-y-1 pl-5 text-muted-foreground">
          <li>
            登入 Hugging Face，在
            <ExternalLink href="https://huggingface.co/settings/tokens">Access Tokens</ExternalLink>
            建立權限為 <span class="font-medium text-foreground">Read</span> 的 Token。
          </li>
          <li>
            用同一個帳號開啟
            <ExternalLink href="https://huggingface.co/pyannote/speaker-diarization-community-1">講者分離模型頁面</ExternalLink>
            ，填寫並接受使用條款。
          </li>
          <li>把 Token 貼到下方。</li>
        </ol>
        <form class="flex items-end gap-2" @submit.prevent="save">
          <div class="flex flex-1 flex-col gap-1.5">
            <Label for="hf-token">Token</Label>
            <Input
              id="hf-token"
              v-model="token"
              type="password"
              autocomplete="off"
              spellcheck="false"
              placeholder="hf_…"
              :aria-invalid="!!error"
              aria-describedby="hf-token-error"
            />
          </div>
          <Button type="submit" :disabled="!token.trim() || saving">{{ saving ? "驗證中…" : "驗證並儲存" }}</Button>
          <Button v-if="editing" type="button" variant="ghost" @click="editing = false; error = null">取消</Button>
        </form>
        <p v-if="error" id="hf-token-error" class="text-destructive" role="alert">{{ error }}</p>
      </template>
    </CardContent>
  </Card>
</template>
