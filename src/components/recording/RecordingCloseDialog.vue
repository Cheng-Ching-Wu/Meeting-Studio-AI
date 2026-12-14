<script setup lang="ts">
// Shown when the window is closed during a recording (the backend blocks the
// close and asks). Quitting stops the recording and keeps what was recorded.
import { ref } from "vue";
import { Loader2 } from "@lucide/vue";
import { toast } from "vue-sonner";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { ipc, IpcError } from "@/lib/ipc";
import { formatClock } from "@/lib/format";
import { useRecordingStore } from "@/stores/recording";

const rec = useRecordingStore();
const quitting = ref(false);

async function quit() {
  quitting.value = true;
  try {
    await ipc.recordingStopAndExit();
  } catch (e) {
    quitting.value = false;
    toast.error(e instanceof IpcError ? e.message : "無法停止錄音");
  }
}
</script>

<template>
  <Dialog :open="rec.closeRequested" @update:open="(v: boolean) => !quitting && (rec.closeRequested = v)">
    <DialogContent class="max-w-md">
      <DialogHeader>
        <DialogTitle>錄音還在進行</DialogTitle>
        <DialogDescription>
          已錄 {{ formatClock(rec.view?.recordedMs ?? 0) }}。關閉應用程式會停止錄音，已錄的內容會保留，下次開啟時可在「會議錄音」頁找到。
        </DialogDescription>
      </DialogHeader>
      <DialogFooter>
        <Button variant="outline" :disabled="quitting" @click="rec.closeRequested = false">繼續錄音</Button>
        <Button variant="destructive" :disabled="quitting" @click="quit">
          <Loader2 v-if="quitting" class="size-4 animate-spin" aria-hidden="true" />
          停止錄音並關閉
        </Button>
      </DialogFooter>
    </DialogContent>
  </Dialog>
</template>
