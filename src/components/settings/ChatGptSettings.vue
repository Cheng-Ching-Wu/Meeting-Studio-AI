<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { useRoute } from "vue-router";
import ExternalLink from "@/components/patterns/ExternalLink.vue";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { ipc, IpcError } from "@/lib/ipc";
import type { ChatGptAccount } from "@/types/backend";
import logo from "@/assets/chatgpt-signin-mark.svg";

const route = useRoute();
const accounts = ref<ChatGptAccount[]>([]);
const welcome = computed(() => accounts.value.find((account) => account.showWelcome));
const current = computed(() => accounts.value.find((account) => account.active));
const error = ref<string | null>(null);
const notice = ref<string | null>(null);
const busy = ref(false);
const signingIn = ref(false);
const cancelling = ref(false);
const welcomeBusy = ref(false);
const section = ref<HTMLElement>();

async function refresh() {
  accounts.value = await ipc.chatgptAccounts();
}

function describe(e: unknown) {
  return e instanceof IpcError ? e.message : "無法處理 ChatGPT 帳號";
}

onMounted(async () => {
  if (route.hash === "#chatgpt-plan") section.value?.scrollIntoView({ block: "start" });
  try {
    await refresh();
  } catch (e) {
    error.value = describe(e);
  }
});
onBeforeUnmount(() => {
  if (signingIn.value) void ipc.chatgptCancelSignIn().catch(() => {});
});

async function action(fn: () => Promise<void>) {
  if (busy.value || signingIn.value) return;
  busy.value = true;
  error.value = null;
  notice.value = null;
  try {
    await fn();
    await refresh();
  } catch (e) {
    error.value = describe(e);
  } finally {
    busy.value = false;
  }
}

async function signIn(account?: ChatGptAccount) {
  if (busy.value || signingIn.value) return;
  signingIn.value = true;
  error.value = null;
  notice.value = null;
  try {
    await ipc.chatgptSignIn(account?.id, account?.connected === true && !account.planEnabled);
    await refresh();
  } catch (e) {
    if (!(e instanceof IpcError) || e.code !== "CHATGPT_SIGNIN_CANCELLED") error.value = describe(e);
  } finally {
    signingIn.value = false;
    cancelling.value = false;
  }
}

async function cancel() {
  cancelling.value = true;
  try {
    await ipc.chatgptCancelSignIn();
  } catch (e) {
    error.value = describe(e);
    cancelling.value = false;
  }
}

async function signOut(id: string) {
  await action(async () => {
    const revoked = await ipc.chatgptSignOut(id);
    notice.value = revoked ? "已登出 ChatGPT。" : "已在本機登出。未確認 OpenAI 已撤銷連線，你可以在 ChatGPT 設定中解除連結。";
  });
}

async function acknowledge() {
  if (!welcome.value || welcomeBusy.value) return;
  welcomeBusy.value = true;
  try {
    await ipc.chatgptWelcomeSeen(welcome.value.id);
    await refresh();
  } catch (e) {
    error.value = describe(e);
  } finally {
    welcomeBusy.value = false;
  }
}
</script>

<template>
  <section id="chatgpt-plan" ref="section" aria-labelledby="chatgpt-plan-heading" class="flex scroll-mt-4 flex-col gap-3">
    <div>
      <h2 id="chatgpt-plan-heading" class="text-sm font-medium">ChatGPT 方案（實驗功能）</h2>
      <p class="mt-1 text-xs text-muted-foreground">符合資格的 Plus／Pro 帳號可用 ChatGPT 方案手動產生摘要。送出逐字稿前仍會請你確認。</p>
    </div>
    <Card class="gap-0 py-0">
      <CardContent class="flex flex-col gap-3 px-4 py-4">
        <div class="flex flex-wrap items-center gap-3">
          <Button
            data-oai-siwc-button
            variant="outline" size="sm"
            class="border-neutral-300 bg-white text-black hover:bg-neutral-100 hover:text-black dark:bg-white dark:hover:bg-neutral-100"
            :disabled="busy || signingIn"
            @click="signIn()"
          >
            <img :src="logo" alt="" class="size-5" />Continue with ChatGPT
          </Button>
          <ExternalLink href="https://chatgpt.com/settings/usage" class="text-sm">管理用量</ExternalLink>
          <ExternalLink href="https://help.openai.com/en/articles/20001542" class="text-sm">查看適用方案</ExternalLink>
        </div>
        <div v-if="signingIn" class="flex flex-wrap items-center gap-2 text-sm" role="status">
          <span>請在系統瀏覽器完成登入與授權。</span>
          <Button variant="ghost" size="sm" :disabled="cancelling" @click="cancel">取消登入</Button>
        </div>
        <div v-if="current?.limited" class="flex flex-wrap items-center gap-2 rounded-md border border-border bg-accent/30 p-3 text-sm" role="status">
          <span class="mr-auto">已達 ChatGPT 用量限制，已暫停新請求。</span>
          <ExternalLink href="https://chatgpt.com/settings/usage" class="rounded-md bg-primary px-3 py-1.5 text-primary-foreground!">管理用量</ExternalLink>
          <Button variant="ghost" size="sm" :disabled="busy || signingIn" @click="action(() => ipc.chatgptClearUsageLimit(current!.id))">已檢查，允許再試</Button>
        </div>
        <ul v-if="accounts.length" class="divide-y divide-border" aria-label="ChatGPT 帳號">
          <li v-for="account in accounts" :key="account.id" class="flex flex-wrap items-center gap-2 py-2">
            <div class="mr-auto min-w-0">
              <p class="break-all text-sm">{{ account.label }} <span class="text-xs text-muted-foreground">· {{ account.id.slice(0, 6) }}</span></p>
              <p class="text-xs text-muted-foreground">
                {{ account.active ? "使用中 · " : "" }}{{ account.connected ? account.planEnabled ? "已授權 ChatGPT 方案" : "方案尚未授權" : "已登出" }}
              </p>
            </div>
            <Button v-if="account.connected && !account.active && account.planEnabled" size="sm" variant="outline" :disabled="busy || signingIn" @click="action(() => ipc.chatgptSelect(account.id))">切換到此帳號</Button>
            <Button
              data-oai-siwc-button
              variant="outline" size="sm"
              class="border-neutral-300 bg-white text-black hover:bg-neutral-100 hover:text-black dark:bg-white dark:hover:bg-neutral-100"
              :aria-label="`Continue with ChatGPT（${account.label}）`"
              :disabled="busy || signingIn"
              @click="signIn(account)"
            ><img :src="logo" alt="" class="size-5" />Continue with ChatGPT</Button>
            <Button v-if="account.connected" size="sm" variant="ghost" :disabled="busy || signingIn" @click="signOut(account.id)">登出</Button>
          </li>
        </ul>
        <p v-if="notice" role="status" class="text-sm text-muted-foreground">{{ notice }}</p>
        <p v-if="error" role="alert" class="text-sm text-destructive">{{ error }}</p>
      </CardContent>
    </Card>
    <Dialog :open="!!welcome" @update:open="(open) => { if (!open) void acknowledge(); }">
      <DialogContent v-if="welcome">
        <DialogHeader>
          <DialogTitle>你正在使用 ChatGPT 方案</DialogTitle>
          <DialogDescription>使用 {{ welcome.label }} 產生符合資格的摘要，會計入你的 ChatGPT 方案用量。你可以在 ChatGPT 設定管理用量。</DialogDescription>
        </DialogHeader>
        <DialogFooter>
          <ExternalLink href="https://chatgpt.com/settings/usage" class="text-sm">管理用量</ExternalLink>
          <Button :disabled="welcomeBusy" @click="acknowledge">知道了</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  </section>
</template>
