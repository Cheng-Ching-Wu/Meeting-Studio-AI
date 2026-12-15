// App updates from this project's GitHub releases (tauri-plugin-updater).
// The update is signed; the plugin checks the signature against the public
// key in tauri.conf.json before running the installer.
import { defineStore } from "pinia";
import { computed, ref } from "vue";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { inTauri, ipc } from "@/lib/ipc";
import { useJobsStore } from "@/stores/jobs";
import { useRecordingStore } from "@/stores/recording";

export type UpdateState =
  | { state: "idle" }
  | { state: "checking" }
  | { state: "upToDate"; checkedAt: number }
  | { state: "available"; version: string; notes: string | null; date: string | null }
  | { state: "downloading"; version: string; received: number; total: number | null }
  | { state: "installing"; version: string }
  | { state: "failed"; message: string };

const AUTO_CHECK_KEY = "updates.auto_check";

function message(e: unknown, fallback: string): string {
  const text = e instanceof Error ? e.message : typeof e === "string" ? e : "";
  return text ? `${fallback}（${text}）` : fallback;
}

export const useUpdatesStore = defineStore("updates", () => {
  const status = ref<UpdateState>({ state: "idle" });
  /** Look for a new version once at start. Default on; the user can turn it off. */
  const autoCheck = ref(true);
  let pending: Update | null = null;

  const jobs = useJobsStore();
  const recording = useRecordingStore();
  /** Installing closes the app: not while recording or while work is running. */
  const blockedBy = computed<string | null>(() => {
    if (recording.active) return "錄音進行中，請先停止錄音再安裝更新。";
    if (jobs.active.length > 0) return "還有背景作業在執行，請等作業完成或取消後再安裝更新。";
    return null;
  });

  async function checkNow(): Promise<UpdateState> {
    if (!inTauri()) return status.value;
    status.value = { state: "checking" };
    try {
      const update = await check({ timeout: 30_000 });
      await pending?.close().catch(() => undefined);
      pending = update;
      status.value = update
        ? { state: "available", version: update.version, notes: update.body ?? null, date: update.date ?? null }
        : { state: "upToDate", checkedAt: Date.now() };
    } catch (e) {
      status.value = { state: "failed", message: message(e, "無法檢查更新，請確認網路連線") };
    }
    return status.value;
  }

  /** Called once at start: reads the setting, then checks if allowed. */
  async function start(): Promise<UpdateState | null> {
    if (!inTauri() || import.meta.env.DEV) return null;
    const all = await ipc.settingsGetAll().catch(() => ({}) as Record<string, unknown>);
    autoCheck.value = all[AUTO_CHECK_KEY] !== false;
    return autoCheck.value ? checkNow() : null;
  }

  async function setAutoCheck(on: boolean) {
    autoCheck.value = on;
    try {
      await ipc.settingsSet(AUTO_CHECK_KEY, on);
    } catch (e) {
      autoCheck.value = !on;
      throw e;
    }
  }

  /** Downloads, verifies and runs the installer; the app closes while it installs. */
  async function install() {
    if (!pending || blockedBy.value) return;
    const version = pending.version;
    status.value = { state: "downloading", version, received: 0, total: null };
    try {
      let received = 0;
      let total: number | null = null;
      await pending.downloadAndInstall((event) => {
        if (event.event === "Started") total = event.data.contentLength ?? null;
        else if (event.event === "Progress") received += event.data.chunkLength;
        else if (event.event === "Finished") {
          status.value = { state: "installing", version };
          return;
        }
        status.value = { state: "downloading", version, received, total };
      });
      status.value = { state: "installing", version };
    } catch (e) {
      status.value = { state: "failed", message: message(e, "更新沒有完成，目前的版本不受影響") };
    }
  }

  return { status, autoCheck, blockedBy, checkNow, start, setAutoCheck, install };
});
