import { defineStore } from "pinia";
import { computed, ref } from "vue";
import { listen } from "@tauri-apps/api/event";
import { toast } from "vue-sonner";
import { inTauri, ipc } from "@/lib/ipc";
import { type LastHeard, silenceWarnings, updateLastHeard } from "@/lib/recording";
import type { MonitorLevel, RecordingNotice, RecordingSession, RecordingTrack, RecordingView } from "@/types/backend";

/** Points kept for the rolling waveform: 30 s at one point per 100 ms. */
export const WAVE_POINTS = 300;

/**
 * The recording runs in the backend; this mirrors it for every page (the
 * sidebar shows it anywhere) from `recording://*` events.
 */
export const useRecordingStore = defineStore("recording", () => {
  const view = ref<RecordingView | null>(null);
  const monitor = ref<MonitorLevel[]>([]);
  const pending = ref<RecordingSession[]>([]);
  /** Recent peaks per track, oldest first. */
  const wave = ref<Record<RecordingTrack, number[]>>({ mic: [], system: [] });
  const lastHeard = ref<LastHeard>({});
  /** The window's close button was pressed while recording. */
  const closeRequested = ref(false);
  /** The finalize job of the recording stopped last (mix, create the meeting). */
  const finalizeJobId = ref<string | null>(null);
  let listening = false;

  const active = computed(() => view.value !== null);
  const warnings = computed(() => (view.value ? silenceWarnings(lastHeard.value, view.value) : []));

  function apply(v: RecordingView | null) {
    if (v && view.value?.sessionId !== v.sessionId) {
      wave.value = { mic: [], system: [] };
      lastHeard.value = {};
    }
    view.value = v;
    if (!v) return;
    if (!v.paused) {
      for (const t of v.tracks) {
        const w = wave.value[t.track];
        w.push(t.peak);
        if (w.length > WAVE_POINTS) w.splice(0, w.length - WAVE_POINTS);
      }
    }
    lastHeard.value = updateLastHeard(lastHeard.value, v);
  }

  async function refreshPending() {
    if (!inTauri()) return;
    pending.value = await ipc.recordingPending().catch(() => pending.value);
  }

  async function start() {
    if (!inTauri() || listening) return;
    listening = true;
    await listen<RecordingView | null>("recording://status", ({ payload }) => {
      const ended = view.value && !payload;
      apply(payload);
      if (ended) void refreshPending();
    });
    await listen<MonitorLevel[]>("recording://monitor", ({ payload }) => (monitor.value = payload));
    await listen<RecordingNotice>("recording://notice", ({ payload }) => {
      toast.error(payload.message, { duration: 30000 });
      finalizeJobId.value = payload.report.job?.id ?? null;
      void refreshPending();
    });
    await listen("recording://close-requested", () => (closeRequested.value = true));
    apply(await ipc.recordingStatus().catch(() => null));
    await refreshPending();
  }

  return { view, monitor, pending, wave, warnings, active, closeRequested, finalizeJobId, start, apply, refreshPending };
});
