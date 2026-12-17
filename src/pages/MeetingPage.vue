<script setup lang="ts">
// Transcript workspace (F-08) with its player (F-09). The player lives here,
// at the workspace level, so it is not rebuilt when tabs are added.
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from "vue";
import { RouterLink, useRoute, useRouter } from "vue-router";
import { useEventListener, useIntervalFn } from "@vueuse/core";
import { toast } from "vue-sonner";
import { AlertTriangle, ArrowLeft, AudioLines, BookA, ChevronDown, Download, GitCompare, History as HistoryIcon, Loader2, Redo2, RotateCcw, Undo2, Users, X, XCircle } from "@lucide/vue";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import AudioPlayer, { type PlayerSpan } from "@/components/meeting/AudioPlayer.vue";
import SpeakerPanel from "@/components/meeting/SpeakerPanel.vue";
import VersionsDialog from "@/components/meeting/VersionsDialog.vue";
import ApplyDictionaryDialog from "@/components/meeting/ApplyDictionaryDialog.vue";
import RetranscribeDialog from "@/components/meeting/RetranscribeDialog.vue";
import AutoSummaryOptions from "@/components/meeting/AutoSummaryOptions.vue";
import RediarizeDialog from "@/components/meeting/RediarizeDialog.vue";
import TranscriptList from "@/components/meeting/TranscriptList.vue";
import TranscriptToolbar from "@/components/meeting/TranscriptToolbar.vue";
import SegmentTimeDialog from "@/components/meeting/SegmentTimeDialog.vue";
import SummaryPanel from "@/components/meeting/SummaryPanel.vue";
import ExportDialog from "@/components/export/ExportDialog.vue";
import AudioExportDialog from "@/components/export/AudioExportDialog.vue";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import EmptyState from "@/components/patterns/EmptyState.vue";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Progress } from "@/components/ui/progress";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Skeleton } from "@/components/ui/skeleton";
import { formatClock, formatDurationLong } from "@/lib/format";
import { ipc, IpcError } from "@/lib/ipc";
import { formatRemaining, isActive, stageLabel, STATUS_LABEL } from "@/lib/jobs";
import { routeTab } from "@/lib/library";
import { LANGUAGE_OPTIONS, MEETING_STATUS_LABEL, speakerHint, speakerProblem } from "@/lib/meetings";
import {
  displayText,
  editValue,
  History,
  meetingLanguage,
  neighbourSegment,
  partBoundaries,
  partDividers,
  segmentAt,
  speakerColor,
  speakerName,
  speakerSpans,
  type Change,
} from "@/lib/transcript";
import { placeTracks, segmentTrack } from "@/lib/tracks";
import { applyReplace, mergeSegments, newSegmentAfter, splitSegment } from "@/lib/segments";
import { filterSegments, findMatches, matchesBySegment, NO_FILTER, replaceText, type Filter } from "@/lib/search";
import { useJobsStore } from "@/stores/jobs";
import { useModelsStore } from "@/stores/models";
import { formatUsd, useCloudAsrStore } from "@/stores/cloudAsr";
import type { MeetingDetail, MeetingLanguage, Peaks, Segment, Speaker, SummaryCitation, Transcript, WorkspaceTab } from "@/types/backend";

const route = useRoute();
const router = useRouter();
const jobs = useJobsStore();
const id = computed(() => String(route.params.id));
const workspaceView = ref<WorkspaceTab>("transcript");
const exportOpen = ref(false);
const audioExportOpen = ref(false);
const activeCitation = shallowRef<SummaryCitation | null>(null);
watch(workspaceView, (tab) => {
  activeCitation.value = null;
  // Remembered so the history page reopens the same tab.
  const m = meeting.value;
  if (m && m.lastTab !== tab) {
    m.lastTab = tab;
    ipc.meetingSetLastTab(m.id, tab).catch(() => {});
  }
});
/** The meeting whose opening request (?tab, ?q, ?seg) has been applied. */
let openedId: string | null = null;

const meeting = ref<MeetingDetail | null>(null);
const transcript = shallowRef<Transcript | null>(null);
const segments = ref<Segment[]>([]);
const peaks = shallowRef<Peaks | null>(null);
const loading = ref(true);
const loadError = ref<string | null>(null);

async function load() {
  loadError.value = null;
  try {
    const m = await ipc.meetingGet(id.value);
    meeting.value = m;
    const opening = openedId !== m.id;
    if (opening) {
      openedId = m.id;
      workspaceView.value = routeTab(route.query.tab, m.lastTab);
      if (typeof route.query.q === "string") query.value = route.query.q;
    }
    if (m.transcriptStatus === "done" || m.version) {
      const [t, p] = await Promise.all([ipc.transcriptGet(id.value), ipc.meetingPeaks(id.value)]);
      transcript.value = t;
      segments.value = t?.segments ?? [];
      peaks.value = p;
      history.clear();
      syncHistoryFlags();
      if (opening && typeof route.query.seg === "string") void openAtSegment(route.query.seg);
    }
  } catch (e) {
    loadError.value = e instanceof IpcError ? e.message : "無法讀取這場會議";
  } finally {
    loading.value = false;
  }
}

onMounted(load);
watch(id, () => {
  openedId = null;
  loading.value = true;
  meeting.value = null;
  transcript.value = null;
  segments.value = [];
  void load();
});

// -- the transcription job -------------------------------------------------
const job = computed(() =>
  jobs.jobs
    .filter((j) => j.meetingId === id.value && j.kind === "transcribe")
    .sort((a, b) => b.createdAt.localeCompare(a.createdAt))[0] ?? null,
);
watch(
  () => job.value?.status,
  (now, before) => {
    if (before && now !== before && !isActive(job.value!)) void load();
  },
);

// -- a recording waiting for recognition (no transcript, no job yet) ---------
const models = useModelsStore();
onMounted(() => models.start());
const cloudAsr = useCloudAsrStore();
onMounted(() => void cloudAsr.refresh().catch(() => {}));
// Follows the processing mode: cloud needs a key, local a downloaded model.
const localAsrReady = computed(() => models.models.some((m) => m.kind === "asr" && (m.status === "ready" || m.status === "bundled")));
const asrReady = computed(() => (cloudAsr.cloudMode ? cloudAsr.configured : localAsrReady.value));
// A failed cloud recognition can run again on this computer with the same options.
const canRunLocally = computed(() => {
  const j = job.value;
  return !!j && j.status === "failed" && !!j.errorCode?.startsWith("CLOUD_ASR") && localAsrReady.value;
});
const switchingLocal = ref(false);
async function transcribeLocally() {
  const j = job.value;
  if (!j || switchingLocal.value) return;
  switchingLocal.value = true;
  try {
    await ipc.meetingTranscribeLocally(j.id);
    await jobs.refresh();
    toast.success("已改用本機辨識", { description: "辨識在背景進行，完成時會通知。" });
  } catch (e) {
    toast.error(e instanceof IpcError ? e.message : "無法改用本機辨識");
  } finally {
    switchingLocal.value = false;
  }
}
const uploadNotice = computed(() => {
  const name = cloudAsr.provider?.name ?? "雲端服務";
  const ms = meeting.value?.durationMs;
  if (!ms) return `將上傳到 ${name}。`;
  const usd = cloudAsr.estimate(ms, startLanguage.value);
  return `將上傳到 ${name}（約 ${formatClock(ms)}${usd === null ? "" : `，預估 ${formatUsd(usd)}，以服務商帳單為準`}）`;
});
const confirmingUpload = ref(false);
const startSummary = ref(false);
const startSummaryOptions = ref<InstanceType<typeof AutoSummaryOptions> | null>(null);
async function requestTranscription() {
  if ((await startSummaryOptions.value?.ensureConsent()) === false) return;
  if (cloudAsr.cloudMode && cloudAsr.needsConfirm) confirmingUpload.value = true;
  else void startTranscription();
}
async function confirmUpload() {
  confirmingUpload.value = false;
  await cloudAsr.markConfirmed().catch(() => {});
  await startTranscription();
}
const startLanguage = ref<MeetingLanguage>("zh");
const startSpeakerMode = ref<"auto" | "exact">("auto");
// Number inputs give undefined when empty.
const startSpeakerCount = ref<number | undefined>();
const startProblem = computed(() => speakerProblem(startSpeakerMode.value, startSpeakerCount.value ?? null, null, null));
const starting = ref(false);
const awaitingTranscription = computed(
  () => !!meeting.value && !job.value && (meeting.value.transcriptStatus === "none" || meeting.value.transcriptStatus === "failed"),
);

async function startTranscription() {
  const m = meeting.value;
  if (!m || starting.value || startProblem.value || !asrReady.value) return;
  starting.value = true;
  try {
    const autoSummary = startSummaryOptions.value?.options();
    await ipc.meetingTranscribe(m.id, {
      language: startLanguage.value,
      speakers: speakerHint(startSpeakerMode.value, startSpeakerCount.value ?? null, null, null),
      autoSummary,
    });
    m.transcriptStatus = "queued";
    await jobs.refresh();
    toast.success("已加入辨識佇列", {
      description: autoSummary ? "辨識完成後會自動排入摘要作業。" : "辨識在背景進行，完成時會通知。",
    });
  } catch (e) {
    toast.error(e instanceof IpcError ? e.message : "無法開始辨識");
  } finally {
    starting.value = false;
  }
}

// -- speakers and the player -------------------------------------------------
const speakers = computed(() => new Map<string, Speaker>((transcript.value?.speakers ?? []).map((s) => [s.id, s])));
const spans = computed<PlayerSpan[]>(() =>
  speakerSpans(segments.value).map((s) => ({
    startMs: s.startMs,
    endMs: s.endMs,
    color: speakerColor(speakers.value.get(s.speakerId)?.colorIndex),
  })),
);
const talkTime = computed(() => {
  const t = new Map<string, number>();
  for (const s of segments.value) if (s.speakerId) t.set(s.speakerId, (t.get(s.speakerId) ?? 0) + s.endMs - s.startMs);
  return t;
});

const player = ref<InstanceType<typeof AudioPlayer> | null>(null);
const list = ref<InstanceType<typeof TranscriptList> | null>(null);
const nowMs = ref(0);
const playing = ref(false);
const activeIndex = computed(() => segmentAt(segments.value, nowMs.value));

// -- search, replace, filters (F-08) -------------------------------------------
const toolbar = ref<InstanceType<typeof TranscriptToolbar> | null>(null);
const query = ref("");
const replacement = ref("");
const filter = ref<Filter>({ ...NO_FILTER });
/** Segments in the speaker / time filter; search and replace work on these. */
const inRange = computed(() => filterSegments(segments.value, { ...filter.value, matchesOnly: false }, []));
const matches = computed(() => findMatches(inRange.value, query.value));
const matchMap = computed(() => matchesBySegment(matches.value));
const visible = computed(() => (filter.value.matchesOnly ? filterSegments(inRange.value, filter.value, matches.value) : inRange.value));
/** Files of a merged import: lines on the waveform, dividers in the transcript. */
const merged = computed(() => meeting.value?.audioLayout === "merged");
const boundaries = computed(() => (merged.value ? partBoundaries(meeting.value?.parts) : []));
const dividers = computed(() => (merged.value ? partDividers(visible.value, meeting.value?.parts) : undefined));
/** A meeting kept as tracks: lanes in the player, "軌 N" in the transcript. */
const tracks = computed(() => (meeting.value?.audioLayout === "tracks" ? placeTracks(meeting.value.tracks) : []));
const segmentTracks = computed(() =>
  tracks.value.length ? new Map(visible.value.map((s) => [s.id, segmentTrack(tracks.value, s.startMs)!])) : undefined,
);
/**
 * The files of a merged or tracks meeting, for the meeting info: start and
 * length on the timeline. Before recognition the starts are estimated by
 * adding up the lengths the files claim.
 */
const partRows = computed(() => {
  const parts = [...(meeting.value?.parts ?? [])].sort((a, b) => a.partIndex - b.partIndex);
  const known = parts.every((p) => p.offsetMs != null);
  let at = 0;
  return parts.map((p) => {
    const startMs = known ? p.offsetMs! : at;
    at = startMs + (p.durationMs ?? 0);
    return { ...p, startMs, color: tracks.value[p.partIndex - 1]?.color ?? null };
  });
});
const partsEstimated = computed(() => partRows.value.some((p) => p.offsetMs == null));
const hasAudio = computed(() => !!meeting.value?.audio || tracks.value.length > 0);
const fallbackPath = computed(() => meeting.value?.audio?.asrInputPath ?? meeting.value?.asrInputPath ?? null);
const visibleActive = computed(() => {
  const playingId = segments.value[activeIndex.value]?.id;
  return playingId ? visible.value.findIndex((s) => s.id === playingId) : -1;
});
const currentMatch = ref(-1);

watch(query, () => {
  // Start from the first match at or after what is playing.
  const i = matches.value.findIndex((m) => (segments.value.find((s) => s.id === m.segmentId)?.endMs ?? 0) > nowMs.value);
  goToMatch(matches.value.length ? Math.max(0, i) : -1);
});
watch(
  () => matches.value.length,
  (n) => {
    if (currentMatch.value >= n) currentMatch.value = n - 1;
    else if (currentMatch.value < 0 && n) currentMatch.value = 0;
  },
);

function goToMatch(i: number) {
  currentMatch.value = i;
  const m = matches.value[i];
  if (m) revealSegment(m.segmentId);
}
const stepMatch = (dir: 1 | -1) => {
  const n = matches.value.length;
  if (n) goToMatch((currentMatch.value + dir + n) % n);
};

async function replaceOne() {
  const m = matches.value[currentMatch.value];
  const s = m && segments.value.find((x) => x.id === m.segmentId);
  if (!m || !s) return;
  await commit(s, replaceText(displayText(s), query.value, replacement.value, m.start));
}

async function replaceAll() {
  const ids = new Set(matches.value.map((m) => m.segmentId));
  const before = segments.value.filter((s) => ids.has(s.id));
  if (!before.length) return;
  const count = matches.value.length;
  const after = before.map((s) => {
    const edited = editValue(s, replaceText(displayText(s), query.value, replacement.value));
    return { ...s, editedText: edited, isEdited: edited !== null };
  });
  if (await replaceRows(before[0]!.id, before, after)) {
    toast.success(`已取代 ${count} 處（${before.length} 段）`, { action: { label: "復原", onClick: () => void undo() } });
  }
}

// Follow playback, unless the user scrolled the list in the last few seconds.
const FOLLOW_PAUSE_MS = 4000;
let userScrolledAt = 0;
watch(visibleActive, (i) => {
  if (playing.value && i >= 0 && Date.now() - userScrolledAt > FOLLOW_PAUSE_MS) list.value?.reveal(i);
});

function seekTo(s: Segment) {
  player.value?.seek(s.startMs);
  nowMs.value = s.startMs;
}

// -- editing, undo / redo -----------------------------------------------------
const history = new History();
const canUndo = ref(false);
const canRedo = ref(false);
function syncHistoryFlags() {
  canUndo.value = history.canUndo;
  canRedo.value = history.canRedo;
}

function applyLocal(c: Change, forward: boolean) {
  if (c.kind === "segments") {
    segments.value = applyReplace(segments.value, forward ? c.before : c.after, forward ? c.after : c.before);
    return;
  }
  const value = forward ? c.after : c.before;
  const i = segments.value.findIndex((s) => s.id === c.segmentId);
  const current = segments.value[i];
  if (!current) return;
  segments.value[i] =
    c.kind === "text" ? { ...current, editedText: value, isEdited: value !== null } : { ...current, speakerId: value };
}

/** Show the change (or its undo) at once, write it, and take it back if the write fails. */
async function save(c: Change, forward: boolean): Promise<boolean> {
  applyLocal(c, forward);
  try {
    if (c.kind === "segments") {
      const [out, into] = forward ? [c.before, c.after] : [c.after, c.before];
      await ipc.segmentsReplace({ meetingId: id.value, versionId: transcript.value!.versionId, remove: out.map((s) => s.id), insert: into });
    } else {
      const value = forward ? c.after : c.before;
      if (c.kind === "text") await ipc.segmentEdit({ segmentId: c.segmentId, text: value });
      else await ipc.segmentSetSpeaker({ segmentId: c.segmentId, speakerId: value });
    }
    return true;
  } catch (e) {
    applyLocal(c, !forward);
    toast.error("段落沒有儲存", { description: e instanceof IpcError ? e.message : undefined });
    return false;
  }
}

async function record(change: Change): Promise<boolean> {
  if (change.kind !== "segments" && change.before === change.after) return false;
  if (!(await save(change, true))) return false;
  history.push(change);
  syncHistoryFlags();
  return true;
}

const commit = (s: Segment, typed: string) =>
  record({ kind: "text", segmentId: s.id, before: s.editedText, after: editValue(s, typed) });
const revert = (s: Segment) => record({ kind: "text", segmentId: s.id, before: s.editedText, after: null });
const setSpeaker = (s: Segment, speakerId: string | null) =>
  record({ kind: "speaker", segmentId: s.id, before: s.speakerId, after: speakerId });

// Structural edits (F-08): each is rows out, rows in, and undoable.
const replaceRows = (segmentId: string, before: Segment[], after: Segment[]) =>
  record({ kind: "segments", segmentId, before, after });

async function splitSegmentAt(s: Segment, text: string, caret: number) {
  const parts = splitSegment(s, text, caret, nowMs.value, crypto.randomUUID());
  if (!parts) {
    toast.info("游標要放在文字中間，兩邊都要有字才能拆分");
    return;
  }
  if (await replaceRows(s.id, [s], parts)) revealSegment(parts[1].id);
}

async function mergeWithNext(s: Segment) {
  const i = segments.value.findIndex((x) => x.id === s.id);
  const next = segments.value[i + 1];
  if (!next) return;
  if (!(await replaceRows(s.id, [s, next], [mergeSegments(s, next)]))) return;
  // Two speakers in one segment: the first one's speaker wins (undoable).
  if (next.speakerId !== s.speakerId) {
    const who = s.speakerId ? speakerName(speakers.value.get(s.speakerId)) : "未指定講者";
    toast.info(`已合併，整段算${who}的發言`, { action: { label: "復原", onClick: () => void undo() } });
  }
}

async function removeSegment(s: Segment) {
  if (await replaceRows(s.id, [s], [])) {
    toast.success("已刪除段落", { action: { label: "復原", onClick: () => void undo() } });
  }
}

async function addAfter(s: Segment) {
  const i = segments.value.findIndex((x) => x.id === s.id);
  const added = newSegmentAfter(s, segments.value[i + 1], crypto.randomUUID());
  if (await replaceRows(added.id, [], [added])) {
    await nextTick();
    revealSegment(added.id);
    list.value?.edit(added.id);
  }
}

const retimeTarget = ref<Segment | null>(null);
async function retime(startMs: number, endMs: number) {
  const s = retimeTarget.value;
  retimeTarget.value = null;
  if (!s || (s.startMs === startMs && s.endMs === endMs)) return;
  if (await replaceRows(s.id, [s], [{ ...s, startMs, endMs }])) revealSegment(s.id);
}

async function undo() {
  const c = history.undo();
  if (!c) return;
  syncHistoryFlags();
  if (!(await save(c, false))) history.restore(c, true);
  syncHistoryFlags();
  revealSegment(c.segmentId);
}

async function redo() {
  const c = history.redo();
  if (!c) return;
  syncHistoryFlags();
  if (!(await save(c, true))) history.restore(c, false);
  syncHistoryFlags();
  revealSegment(c.segmentId);
}

// -- speakers and versions -------------------------------------------------------
/** Re-read after changes that make a new version (segment ids change). */
async function reloadTranscript() {
  const [m, t] = await Promise.all([ipc.meetingGet(id.value), ipc.transcriptGet(id.value)]);
  meeting.value = m;
  transcript.value = t;
  segments.value = t?.segments ?? [];
  history.clear();
  syncHistoryFlags();
}

function patchSpeaker(speakerId: string, patch: Partial<Speaker>) {
  const t = transcript.value;
  if (!t) return;
  transcript.value = { ...t, speakers: t.speakers.map((s) => (s.id === speakerId ? { ...s, ...patch } : s)) };
}

async function updateSpeaker(s: Speaker, displayName: string | null, colorIndex: number) {
  try {
    await ipc.speakerUpdate({ speakerId: s.id, displayName, colorIndex });
    patchSpeaker(s.id, { displayName, colorIndex });
  } catch (e) {
    toast.error("講者沒有儲存", { description: e instanceof IpcError ? e.message : undefined });
  }
}

async function addSpeaker() {
  const t = transcript.value;
  if (!t) return;
  try {
    const s = await ipc.speakerAdd(id.value, null);
    transcript.value = { ...t, speakers: [...t.speakers, s] };
    toast.success(`已新增${speakerName(s)}`, { description: "點段落左側的講者名稱，就能把段落指定給這位講者。" });
  } catch (e) {
    toast.error("無法新增講者", { description: e instanceof IpcError ? e.message : undefined });
  }
}

async function removeSpeaker(s: Speaker) {
  const t = transcript.value;
  if (!t) return;
  try {
    await ipc.speakerRemove(s.id);
    transcript.value = { ...t, speakers: t.speakers.filter((x) => x.id !== s.id) };
    toast.success(`已移除${speakerName(s)}`);
  } catch (e) {
    toast.error("無法移除講者", { description: e instanceof IpcError ? e.message : undefined });
  }
}

const pendingMerge = ref<{ from: Speaker; into: Speaker } | null>(null);
const mergeCount = computed(() => segments.value.filter((s) => s.speakerId === pendingMerge.value?.from.id).length);
const working = ref(false);

async function confirmMerge() {
  const m = pendingMerge.value;
  if (!m || working.value) return;
  working.value = true;
  const before = meeting.value?.version?.versionNo;
  try {
    await ipc.speakersMerge({ meetingId: id.value, from: [m.from.id], into: m.into.id });
    await reloadTranscript();
    toast.success(`已把${speakerName(m.from)}併入${speakerName(m.into)}`, {
      description: before ? `合併前的內容保留在第 ${before} 版。` : undefined,
    });
    pendingMerge.value = null;
  } catch (e) {
    toast.error("合併失敗", { description: e instanceof IpcError ? e.message : undefined });
  } finally {
    working.value = false;
  }
}

const versionDialog = ref(false);
const historyDialog = ref(false);
const dictionaryDialog = ref(false);
const rediarizeDialog = ref(false);
/** A job running (or failed) for a meeting that already has a transcript: a re-run. */
const rerunJob = computed(() => (transcript.value && job.value && job.value.status !== "succeeded" && job.value.status !== "cancelled" ? job.value : null));
// Remaining time of the running job. The clock ticks every second, but the
// text (and so the page) only changes when the estimate does.
const clock = ref(Date.now());
useIntervalFn(() => (clock.value = Date.now()), 1000);
const jobEta = computed(() => {
  const j = job.value;
  if (!j || j.status !== "running" || j.progress === null) return null;
  const left = formatRemaining(jobs.remaining(j, clock.value));
  return left ? `預計還要${left}` : "正在估算剩餘時間";
});
const hasChanges = computed(
  () => segments.value.some((s) => s.isEdited) || (transcript.value?.speakers ?? []).some((s) => s.displayName),
);
const retranscribeDialog = ref(false);
const retranscribeTarget = ref<Segment | null>(null);

function openRetranscribe(s: Segment) {
  retranscribeTarget.value = s;
  retranscribeDialog.value = true;
}
/** The current version as edited on screen, for comparing. */
const liveTranscript = computed(() => (transcript.value ? { ...transcript.value, segments: segments.value } : null));
const versionNote = ref("");

async function createVersion() {
  if (working.value) return;
  working.value = true;
  const saved = meeting.value?.version?.versionNo;
  try {
    await ipc.transcriptCreateVersion(id.value, versionNote.value.trim() || null);
    await reloadTranscript();
    toast.success(saved ? `已保存第 ${saved} 版` : "已保存版本", {
      description: "接下來的修改會記在新的版本，保存的版本不會再變動。",
    });
    versionDialog.value = false;
    versionNote.value = "";
  } catch (e) {
    toast.error("無法建立版本", { description: e instanceof IpcError ? e.message : undefined });
  } finally {
    working.value = false;
  }
}

function revealSegment(segmentId: string) {
  list.value?.reveal(visible.value.findIndex((s) => s.id === segmentId));
}

/** Opened from a search hit: select the match in that segment and cue the audio there. */
async function openAtSegment(segmentId: string) {
  await nextTick();
  const i = matches.value.findIndex((m) => m.segmentId === segmentId);
  if (i >= 0) goToMatch(i);
  else revealSegment(segmentId);
  const s = segments.value.find((x) => x.id === segmentId);
  if (s) seekTo(s);
}

// -- keyboard (F-09) ----------------------------------------------------------
function typing(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  const tag = target.tagName;
  return tag === "TEXTAREA" || tag === "SELECT" || (tag === "INPUT" && (target as HTMLInputElement).type !== "button");
}

useEventListener(window, "keydown", (e: KeyboardEvent) => {
  if ((e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === "f" && toolbar.value && !document.querySelector("[role=dialog]")) {
    e.preventDefault();
    toolbar.value?.focus();
    return;
  }
  if (!player.value || typing(e.target) || e.altKey) return;
  // Menus and dialogs handle their own keys.
  if (document.querySelector("[role=dialog],[role=listbox],[role=menu]")) return;
  const mod = e.ctrlKey || e.metaKey;
  if (mod && e.key.toLowerCase() === "z") {
    e.preventDefault();
    void (e.shiftKey ? redo() : undo());
  } else if (mod && e.key.toLowerCase() === "y") {
    e.preventDefault();
    void redo();
  } else if (mod) {
    return;
  } else if (e.key === " " && !(e.target instanceof HTMLButtonElement)) {
    e.preventDefault();
    player.value.toggle();
  } else if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
    e.preventDefault();
    const dir = e.key === "ArrowRight" ? 1 : -1;
    if (e.shiftKey) {
      const i = neighbourSegment(segments.value, nowMs.value, dir);
      const target = segments.value[i];
      if (target) {
        seekTo(target);
        revealSegment(target.id);
      }
    } else player.value.skip(dir * 5);
  } else if (e.key === "+" || e.key === "=") {
    player.value.stepRate(1);
  } else if (e.key === "-") {
    player.value.stepRate(-1);
  }
});

// Saved edits are written as they are made; this only guards an open editor.
function beforeUnload(e: BeforeUnloadEvent) {
  if (list.value?.editing) e.preventDefault();
}
window.addEventListener("beforeunload", beforeUnload);
onBeforeUnmount(() => window.removeEventListener("beforeunload", beforeUnload));

// -- what to show -------------------------------------------------------------
const settings = computed(() => meeting.value?.version?.settings ?? null);
// The OpenAI-compatible endpoint has no speaker separation to run again.
const noDiarization = computed(() => settings.value?.engine === "cloud" && settings.value?.provider === "openai_compat");
const warnings = computed(() => settings.value?.warnings ?? []);
const LANGUAGE_LABEL: Record<string, string> = { zh: "中文", en: "英文", ja: "日文", ko: "韓文", "zh-en": "中英混合", auto: "自動偵測" };
const runInfo = computed(() => {
  const s = settings.value;
  if (!s) return [];
  const out: string[] = [];
  const detected = s.language?.detected ?? s.language?.requested;
  if (detected) out.push(`語言：${LANGUAGE_LABEL[detected] ?? detected}`);
  if (s.device?.kind) out.push(s.device.kind === "cuda" ? "GPU 辨識" : "CPU 辨識");
  if (meeting.value?.version) out.push(`第 ${meeting.value.version.versionNo} 版`);
  return out;
});
</script>

<template>
  <div class="flex h-full flex-col">
    <header class="flex items-start gap-3 border-b border-border px-8 py-4">
      <Button variant="ghost" size="icon" class="-ml-2 mt-0.5" aria-label="返回會議清單" @click="router.push({ name: 'history' })">
        <ArrowLeft class="size-4" aria-hidden="true" />
      </Button>
      <div class="min-w-0 flex-1">
        <template v-if="meeting">
          <h1 class="selectable truncate text-lg font-semibold tracking-tight">{{ meeting.title }}</h1>
          <p class="mt-0.5 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
            <span>{{ meeting.meetingDate }}</span>
            <span v-if="meeting.durationMs">{{ formatDurationLong(meeting.durationMs) }}</span>
            <span v-for="info in runInfo" :key="info">{{ info }}</span>
            <Popover v-if="partRows.length">
              <PopoverTrigger as-child>
                <button type="button" class="flex items-center gap-0.5 rounded hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring">
                  {{ meeting.audioLayout === "tracks" ? `${partRows.length} 個音軌` : `合併自 ${partRows.length} 個音檔` }}
                  <ChevronDown class="size-3" aria-hidden="true" />
                </button>
              </PopoverTrigger>
              <PopoverContent align="start" class="w-96">
                <h2 class="text-sm font-medium">{{ meeting.audioLayout === "tracks" ? "各音軌（分開保存）" : "各段音檔（已合併）" }}</h2>
                <table class="mt-2 w-full text-xs">
                  <thead class="text-muted-foreground">
                    <tr>
                      <th scope="col" class="py-1 text-left font-normal">段</th>
                      <th scope="col" class="py-1 text-left font-normal">檔名</th>
                      <th scope="col" class="py-1 text-right font-normal">起點</th>
                      <th scope="col" class="py-1 text-right font-normal">長度</th>
                    </tr>
                  </thead>
                  <tbody>
                    <tr v-for="p in partRows" :key="p.partIndex" class="border-t border-border">
                      <td class="py-1.5 pr-2">
                        <span class="inline-flex items-center gap-1.5">
                          <span v-if="p.color" class="size-2 rounded-full" :style="{ backgroundColor: p.color }" aria-hidden="true" />{{ p.partIndex }}
                        </span>
                      </td>
                      <td class="selectable max-w-0 truncate py-1.5 pr-2 font-mono" :title="p.fileName">{{ p.fileName }}</td>
                      <td class="py-1.5 text-right font-mono tabular-nums">{{ formatClock(p.startMs) }}</td>
                      <td class="py-1.5 pl-2 text-right font-mono tabular-nums">{{ p.durationMs != null ? formatClock(p.durationMs) : "—" }}</td>
                    </tr>
                  </tbody>
                </table>
                <p v-if="partsEstimated" class="mt-2 text-[11px] text-muted-foreground">起點依檔案標示的長度估算，語音辨識完成後會更新為實際值。</p>
              </PopoverContent>
            </Popover>
            <Badge v-for="t in meeting.tags" :key="t" variant="secondary" class="font-normal">{{ t }}</Badge>
          </p>
        </template>
        <Skeleton v-else-if="loading" class="h-7 w-64" />
      </div>
      <div v-if="transcript && workspaceView === 'transcript'" class="flex shrink-0 items-center gap-1">
        <Button
          variant="ghost"
          size="sm"
          :disabled="!!(job && isActive(job)) || noDiarization"
          :title="noDiarization ? '這場會議用 OpenAI 相容端點辨識，那個服務沒有講者分離' : undefined"
          @click="rediarizeDialog = true"
        >
          <Users class="size-4" aria-hidden="true" />重跑講者
        </Button>
        <Button variant="ghost" size="sm" @click="dictionaryDialog = true">
          <BookA class="size-4" aria-hidden="true" />套用字典
        </Button>
        <Button variant="ghost" size="sm" @click="historyDialog = true">
          <GitCompare class="size-4" aria-hidden="true" />版本記錄
        </Button>
        <Button variant="outline" size="sm" class="mr-2" @click="versionDialog = true">
          <HistoryIcon class="size-4" aria-hidden="true" />建立版本
        </Button>
        <Button variant="ghost" size="icon" :disabled="!canUndo" aria-label="復原（Ctrl+Z）" @click="undo">
          <Undo2 class="size-4" aria-hidden="true" />
        </Button>
        <Button variant="ghost" size="icon" :disabled="!canRedo" aria-label="重做（Ctrl+Y）" @click="redo">
          <Redo2 class="size-4" aria-hidden="true" />
        </Button>
      </div>
      <DropdownMenu v-if="meeting">
        <DropdownMenuTrigger as-child>
          <Button variant="outline" size="sm" class="shrink-0">
            <Download class="size-4" aria-hidden="true" />匯出<ChevronDown class="size-3.5" aria-hidden="true" />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end">
          <DropdownMenuItem @select="exportOpen = true"><Download class="size-4" aria-hidden="true" />匯出逐字稿…</DropdownMenuItem>
          <DropdownMenuItem @select="audioExportOpen = true"><AudioLines class="size-4" aria-hidden="true" />下載音檔…</DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
    </header>

    <p v-if="loadError" role="alert" class="px-8 py-6 text-sm text-destructive">{{ loadError }}</p>

    <!-- A recording not transcribed yet: listen, then start recognition. -->
    <div v-else-if="meeting && !transcript && !loading && awaitingTranscription" class="flex flex-col gap-6 px-8 py-6">
      <AudioPlayer
        v-if="hasAudio"
        ref="player"
        :path="meeting.audio?.path ?? ''"
        :fallback-path="fallbackPath"
        :tracks="tracks"
        :peaks="null"
        :duration-ms="meeting.durationMs"
        :spans="[]"
        :boundaries="boundaries"
      />
      <section aria-labelledby="start-title" class="flex max-w-xl flex-col gap-4 rounded-lg border border-border bg-card px-4 py-4">
        <div>
          <h2 id="start-title" class="flex items-center gap-2 text-sm font-medium">
            <AudioLines class="size-4 text-primary" aria-hidden="true" />
            {{ meeting.transcriptStatus === "failed" ? "語音辨識失敗，可以重新開始" : "還沒有逐字稿" }}
          </h2>
          <p class="mt-1 text-xs text-muted-foreground">
            {{ cloudAsr.cloudMode ? uploadNotice : "確認錄音內容後，開始在本機辨識成逐字稿。" }}
          </p>
        </div>
        <div class="grid grid-cols-[6rem_minmax(0,1fr)] items-center gap-x-4 gap-y-3">
          <label for="start-language" class="text-sm">語言</label>
          <Select v-model="startLanguage">
            <SelectTrigger id="start-language" class="w-56"><SelectValue /></SelectTrigger>
            <SelectContent>
              <SelectItem v-for="o in LANGUAGE_OPTIONS" :key="o.value" :value="o.value">{{ o.label }}</SelectItem>
            </SelectContent>
          </Select>
          <label for="start-speakers" class="text-sm">講者人數</label>
          <div class="flex items-center gap-2">
            <Select v-model="startSpeakerMode">
              <SelectTrigger id="start-speakers" class="w-36"><SelectValue /></SelectTrigger>
              <SelectContent>
                <SelectItem value="auto">自動判斷</SelectItem>
                <SelectItem value="exact">指定人數</SelectItem>
              </SelectContent>
            </Select>
            <Input
              v-if="startSpeakerMode === 'exact'"
              v-model.number="startSpeakerCount"
              type="number"
              min="1"
              max="50"
              class="w-20"
              aria-label="講者人數"
            />
          </div>
        </div>
        <p v-if="!asrReady && cloudAsr.cloudMode" role="alert" class="text-xs text-warning">
          雲端語音辨識還沒有 API 金鑰，請到
          <RouterLink :to="{ name: 'settings' }" class="underline underline-offset-2">系統設定</RouterLink>
          填入。
        </p>
        <p v-else-if="!asrReady && models.models.length" role="alert" class="text-xs text-warning">
          還沒有可用的語音辨識模型，請到
          <RouterLink :to="{ name: 'models' }" class="underline underline-offset-2">模型管理</RouterLink>
          下載一個。
        </p>
        <p v-else-if="startProblem" role="alert" class="text-xs text-destructive">{{ startProblem }}</p>
        <AutoSummaryOptions
          ref="startSummaryOptions"
          v-model="startSummary"
          class="border-t border-border pt-4"
          :disabled="starting"
          scope="套用到這場會議。"
        />
        <p v-if="startSummaryOptions?.problem" class="text-xs text-muted-foreground">{{ startSummaryOptions.problem }}</p>
        <div class="flex justify-end">
          <Button size="sm" :disabled="starting || !!startProblem || !asrReady || !!startSummaryOptions?.problem" @click="requestTranscription">
            <Loader2 v-if="starting" class="size-4 animate-spin" aria-hidden="true" />
            開始辨識
          </Button>
        </div>
      </section>
    </div>

    <!-- Not transcribed yet: the job's state, from the background queue. -->
    <section
      v-else-if="meeting && !transcript && !loading"
      aria-labelledby="job-title"
      class="mx-8 my-6 flex max-w-xl flex-col gap-3 rounded-lg border border-border bg-card px-4 py-4"
    >
      <h2 id="job-title" class="flex items-center gap-2 text-sm font-medium">
        <Loader2 v-if="job && isActive(job)" class="size-4 animate-spin text-primary" aria-hidden="true" />
        <XCircle v-else-if="job?.status === 'failed'" class="size-4 text-destructive" aria-hidden="true" />
        語音辨識：{{ job ? STATUS_LABEL[job.status] : MEETING_STATUS_LABEL[meeting.transcriptStatus] }}
      </h2>
      <template v-if="job && isActive(job)">
        <Progress v-if="job.status === 'running' && job.progress !== null" :model-value="job.progress * 100" class="h-1.5" aria-label="語音辨識進度" />
        <p class="flex gap-3 text-xs text-muted-foreground" role="status">
          <span>{{ job.status === "queued" ? "等待其他作業完成" : stageLabel(job.stage) }}</span>
          <span v-if="job.status === 'running' && job.progress !== null">{{ Math.floor(job.progress * 100) }}%</span>
          <span v-if="jobEta">{{ jobEta }}</span>
        </p>
        <p class="text-xs text-muted-foreground">可以離開這個頁面，辨識會在背景繼續，完成時會通知。</p>
        <div class="flex justify-end">
          <Button variant="ghost" size="sm" @click="jobs.cancel(job)">取消辨識</Button>
        </div>
      </template>
      <template v-else-if="job && ['failed', 'cancelled', 'interrupted'].includes(job.status)">
        <p v-if="job.errorMessage && job.status !== 'cancelled'" role="alert" class="text-sm text-destructive">{{ job.errorMessage }}</p>
        <p class="text-xs text-muted-foreground">
          重試時會接續已完成的部分。<template v-if="canRunLocally">也可以改用這台電腦上的模型辨識，不再上傳。</template>
        </p>
        <div class="flex justify-end gap-2">
          <Button v-if="canRunLocally" variant="outline" size="sm" :disabled="switchingLocal" @click="transcribeLocally">
            <Loader2 v-if="switchingLocal" class="size-3.5 animate-spin" aria-hidden="true" />改用本機辨識
          </Button>
          <Button variant="outline" size="sm" @click="jobs.retry(job)">
            <RotateCcw class="size-3.5" aria-hidden="true" />重試
          </Button>
        </div>
      </template>
      <p v-else class="text-xs text-muted-foreground">找不到這場會議的辨識作業。</p>
    </section>

    <template v-else-if="meeting && transcript">
      <div
        v-if="rerunJob"
        class="flex flex-col gap-2 border-b border-border bg-muted/40 px-8 py-3"
        :role="rerunJob.status === 'failed' ? 'alert' : 'status'"
      >
        <template v-if="isActive(rerunJob)">
          <div class="flex items-center gap-3 text-sm">
            <Loader2 class="size-4 animate-spin text-primary" aria-hidden="true" />
            <span class="font-medium">重新處理中</span>
            <span class="text-xs text-muted-foreground">
              {{ rerunJob.status === "queued" ? "等待其他作業完成" : stageLabel(rerunJob.stage) }}
              <template v-if="rerunJob.status === 'running' && rerunJob.progress !== null">· {{ Math.floor(rerunJob.progress * 100) }}%</template>
              <template v-if="jobEta">· {{ jobEta }}</template>
            </span>
            <Button variant="ghost" size="sm" class="ml-auto" @click="jobs.cancel(rerunJob)">取消</Button>
          </div>
          <p class="text-xs text-muted-foreground">完成後會產生新版本並自動切換；這段期間在目前版本做的修改不會帶到新版本。</p>
        </template>
        <div v-else class="flex items-center gap-3 text-sm">
          <XCircle class="size-4 shrink-0 text-destructive" aria-hidden="true" />
          <span class="min-w-0 flex-1">重新處理{{ STATUS_LABEL[rerunJob.status] }}<template v-if="rerunJob.errorMessage">：{{ rerunJob.errorMessage }}</template></span>
          <Button variant="outline" size="sm" @click="jobs.retry(rerunJob)"><RotateCcw class="size-3.5" aria-hidden="true" />重試</Button>
          <Button variant="ghost" size="icon" class="size-8" aria-label="關閉" @click="jobs.dismiss(rerunJob)"><X class="size-4" aria-hidden="true" /></Button>
        </div>
      </div>
      <div class="flex flex-col gap-3 border-b border-border px-8 py-4">
        <AudioPlayer
          v-if="hasAudio"
          ref="player"
          :path="meeting.audio?.path ?? ''"
          :fallback-path="fallbackPath"
          :tracks="tracks"
          :peaks="peaks"
          :duration-ms="meeting.durationMs"
          :spans="spans"
          :reference-range="activeCitation"
          :boundaries="boundaries"
          @time="nowMs = $event"
          @playing="playing = $event"
        />
        <SpeakerPanel
          v-if="workspaceView === 'transcript'"
          :speakers="transcript.speakers"
          :talk-time="talkTime"
          class="-ml-2"
          @rename="(s, name) => updateSpeaker(s, name, s.colorIndex)"
          @color="(s, i) => updateSpeaker(s, s.displayName, i)"
          @merge="(from, into) => (pendingMerge = { from, into })"
          @add="addSpeaker"
          @remove="removeSpeaker"
        />
        <ul v-if="workspaceView === 'transcript' && warnings.length" class="flex flex-col gap-1" aria-label="辨識提醒">
          <li v-for="w in warnings" :key="w.code" class="flex items-start gap-2 text-xs text-warning">
            <AlertTriangle class="mt-px size-3.5 shrink-0" aria-hidden="true" />{{ w.message }}
          </li>
        </ul>
      </div>
      <div class="flex gap-2 border-b border-border px-8 py-2" role="group" aria-label="會議工作區">
        <Button size="sm" :variant="workspaceView === 'transcript' ? 'secondary' : 'ghost'" :aria-pressed="workspaceView === 'transcript'" @click="workspaceView = 'transcript'">逐字稿</Button>
        <Button size="sm" :variant="workspaceView === 'summary' ? 'secondary' : 'ghost'" :aria-pressed="workspaceView === 'summary'" @click="workspaceView = 'summary'">摘要</Button>
      </div>
      <SummaryPanel
        v-if="workspaceView === 'summary'"
        :meeting-id="id"
        :version-id="transcript.versionId"
        :title="meeting.title"
        :date="meeting.meetingDate"
        :has-audio="hasAudio"
        :speakers="transcript.speakers"
        @seek="(source) => (activeCitation = { ...source })"
        @clear-citation="activeCitation = null"
      />
      <template v-else>
      <TranscriptToolbar
        v-if="segments.length"
        ref="toolbar"
        v-model:query="query"
        v-model:replacement="replacement"
        v-model:filter="filter"
        :speakers="transcript.speakers"
        :match-count="matches.length"
        :current="currentMatch"
        :shown="visible.length"
        :total="segments.length"
        @next="stepMatch(1)"
        @prev="stepMatch(-1)"
        @replace-one="replaceOne"
        @replace-all="replaceAll"
      />
      <EmptyState
        v-if="segments.length && !visible.length"
        title="沒有符合篩選條件的段落"
        description="調整或清除篩選條件後再看看。"
      />
      <TranscriptList
        v-if="visible.length"
        ref="list"
        :segments="visible"
        :speakers="speakers"
        :active-index="visibleActive"
        :matches="matchMap"
        :current-match="currentMatch"
        :dividers="dividers"
        :tracks="segmentTracks"
        @seek="seekTo"
        @play-segment="(s) => player?.playRange(s.startMs, s.endMs)"
        @commit="commit"
        @revert="revert"
        @set-speaker="setSpeaker"
        @retranscribe="openRetranscribe"
        @split="splitSegmentAt"
        @merge-next="mergeWithNext"
        @add-after="addAfter"
        @retime="(s) => (retimeTarget = s)"
        @remove="removeSegment"
        @user-scroll="userScrolledAt = Date.now()"
      />
      <EmptyState v-else-if="!segments.length" title="這段錄音沒有辨識出任何語音" description="可能整段都是靜音或音量太小。可以播放確認，或檢查錄音的聲道設定後重新匯入。" />
      <p class="border-t border-border px-8 py-1.5 text-[11px] text-muted-foreground">
        雙擊段落即可編輯，修改會自動儲存。空白鍵播放／暫停，←／→ 前後 5 秒，Shift+←／→ 上一段／下一段，+／- 調整速度。
      </p>
      </template>
    </template>

    <div v-else-if="loading" class="flex flex-col gap-3 px-8 py-6">
      <Skeleton class="h-20 w-full" />
      <Skeleton v-for="i in 6" :key="i" class="h-12 w-full" />
    </div>

    <Dialog :open="!!pendingMerge" @update:open="(o) => !o && (pendingMerge = null)">
      <DialogContent v-if="pendingMerge" class="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>把{{ speakerName(pendingMerge.from) }}併入{{ speakerName(pendingMerge.into) }}？</DialogTitle>
          <DialogDescription>
            {{ speakerName(pendingMerge.from) }}的 {{ mergeCount }} 個段落會改成{{ speakerName(pendingMerge.into) }}。
            合併前的內容會保存成一個版本，之後仍可查看。
          </DialogDescription>
        </DialogHeader>
        <DialogFooter>
          <Button variant="ghost" @click="pendingMerge = null">取消</Button>
          <Button :disabled="working" @click="confirmMerge">
            <Loader2 v-if="working" class="size-4 animate-spin" aria-hidden="true" />合併
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>

    <ExportDialog :meeting-id="exportOpen ? id : null" @close="exportOpen = false" />
    <AudioExportDialog :meeting-id="audioExportOpen ? id : null" @close="audioExportOpen = false" />
    <VersionsDialog v-if="liveTranscript" v-model:open="historyDialog" :meeting-id="id" :current="liveTranscript" @restored="reloadTranscript" />

    <ApplyDictionaryDialog v-if="transcript" v-model:open="dictionaryDialog" :meeting-id="id" @applied="reloadTranscript" />

    <SegmentTimeDialog
      :segment="retimeTarget"
      :now-ms="nowMs"
      :duration-ms="meeting?.durationMs ?? null"
      @save="retime"
      @close="retimeTarget = null"
    />

    <RediarizeDialog
      v-if="transcript"
      v-model:open="rediarizeDialog"
      :meeting-id="id"
      :speaker-count="new Set(segments.map((s) => s.speakerId).filter(Boolean)).size"
      :has-changes="hasChanges"
      :cloud="settings?.engine === 'cloud'"
      :duration-ms="meeting?.durationMs ?? null"
      :language="settings?.language?.requested"
    />

    <RetranscribeDialog
      v-model:open="retranscribeDialog"
      :meeting-id="id"
      :segment="retranscribeTarget"
      :default-language="meetingLanguage(settings?.language)"
      @play="(start, end) => player?.playRange(start, end)"
      @applied="reloadTranscript"
    />

    <Dialog v-model:open="versionDialog">
      <DialogContent class="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>建立版本</DialogTitle>
          <DialogDescription>
            把目前的逐字稿保存下來，保存後不會再變動；接下來的修改會記在新的版本。
          </DialogDescription>
        </DialogHeader>
        <div class="flex flex-col gap-1.5">
          <label for="version-note" class="text-xs font-medium">說明（可不填）</label>
          <Input id="version-note" v-model="versionNote" maxlength="200" placeholder="例如：校對完前半場" @keydown.enter.prevent="createVersion" />
        </div>
        <DialogFooter>
          <Button variant="ghost" @click="versionDialog = false">取消</Button>
          <Button :disabled="working" @click="createVersion">
            <Loader2 v-if="working" class="size-4 animate-spin" aria-hidden="true" />保存
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
    <Dialog :open="confirmingUpload" @update:open="(open) => { if (!open) confirmingUpload = false; }">
      <DialogContent>
        <DialogHeader>
          <DialogTitle>上傳錄音到 {{ cloudAsr.provider?.name }}？</DialogTitle>
          <DialogDescription>{{ uploadNotice }}</DialogDescription>
        </DialogHeader>
        <p class="text-sm text-muted-foreground">
          錄音會壓縮後上傳，由服務辨識並依音訊長度向你的帳戶收費；完成後程式會要求服務刪除這份音檔與結果。
        </p>
        <DialogFooter>
          <Button variant="outline" @click="confirmingUpload = false">取消</Button>
          <Button @click="confirmUpload">上傳並開始辨識</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  </div>
</template>
