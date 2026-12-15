<script setup lang="ts">
// Shown instead of the app when the data folder named in location.json is
// missing (an external drive not connected, a changed drive letter). The
// app never opens an empty database in its place.
import { onMounted, ref } from "vue";
import { open } from "@tauri-apps/plugin-dialog";
import { toast } from "vue-sonner";
import { FolderSearch, HardDrive, Loader2, RotateCw } from "@lucide/vue";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Toaster } from "@/components/ui/sonner";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { ipc, IpcError } from "@/lib/ipc";
import type { LocationRecovery } from "@/types/backend";

defineProps<{ recovery: LocationRecovery }>();

const busy = ref(false);
// Settings (the theme among them) live in the database this start could not
// open: the default dark theme applies.
onMounted(() => {
  document.documentElement.classList.add("dark");
  document.documentElement.style.colorScheme = "dark";
});
const confirmDefault = ref(false);

async function run(action: () => Promise<void>, fallback: string) {
  busy.value = true;
  try {
    await action(); // restarts the app on success
  } catch (e) {
    toast.error(e instanceof IpcError ? e.message : fallback);
    busy.value = false;
  }
}

async function pick() {
  const path = await open({ directory: true, multiple: false, title: "選擇 Meeting Studio 的資料夾（內含 meeting-studio.db）" });
  if (typeof path === "string") await run(() => ipc.locationRecoverUse(path), "無法使用這個資料夾");
}
</script>

<template>
  <main class="flex min-h-screen items-center justify-center bg-background p-8">
    <Card class="w-full max-w-xl gap-4 py-6">
      <CardHeader class="px-6">
        <CardTitle class="flex items-center gap-2 text-base"><HardDrive class="size-5 text-warning" aria-hidden="true" />找不到資料位置</CardTitle>
        <CardDescription>
          <template v-if="recovery.missing">
            資料設定存放在 <span class="font-mono text-xs break-all text-foreground">{{ recovery.missing }}</span>，但目前讀不到這個資料夾。
            如果放在外接硬碟或網路磁碟，請確認已經連接後重試。
          </template>
          <template v-else>記錄資料位置的檔案無法讀取。請選擇資料所在的資料夾，或改用預設位置。</template>
        </CardDescription>
      </CardHeader>
      <CardContent class="flex flex-col gap-3 px-6 text-sm">
        <p class="text-muted-foreground">你的資料沒有被刪除，應用程式也不會在其他地方建立空的資料庫。</p>
        <div class="flex flex-col gap-2">
          <Button class="justify-start" :disabled="busy" @click="run(ipc.locationRecoverRetry, '無法重新啟動')">
            <Loader2 v-if="busy" class="size-4 animate-spin" aria-hidden="true" /><RotateCw v-else class="size-4" aria-hidden="true" />磁碟已連接，重試
          </Button>
          <Button variant="outline" class="justify-start" :disabled="busy" @click="pick">
            <FolderSearch class="size-4" aria-hidden="true" />資料在別的位置（例如磁碟代號變了）…
          </Button>
          <Button variant="ghost" class="justify-start text-muted-foreground" :disabled="busy" @click="confirmDefault = true">改用預設位置…</Button>
        </div>
      </CardContent>
    </Card>

    <Dialog :open="confirmDefault" @update:open="(o) => !busy && (confirmDefault = o)">
      <DialogContent class="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>改用預設位置？</DialogTitle>
          <DialogDescription>
            會改用 <span class="font-mono text-xs break-all">{{ recovery.defaultDir }}</span>。那裡可能沒有資料，或只有搬移前的舊資料。
            原本位置的資料不會被刪除，之後可以在「設定」→「資料儲存」搬回來。
          </DialogDescription>
        </DialogHeader>
        <DialogFooter>
          <Button variant="ghost" :disabled="busy" @click="confirmDefault = false">取消</Button>
          <Button :disabled="busy" @click="run(ipc.locationRecoverDefault, '無法切換位置')">改用預設位置</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
    <Toaster position="bottom-right" theme="dark" rich-colors close-button />
  </main>
</template>
