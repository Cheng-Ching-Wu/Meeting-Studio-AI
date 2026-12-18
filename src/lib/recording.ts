// Recording page helpers: device choices, meters, silence warnings.

import type { DeviceChoice, DeviceList, RecordingTrack, RecordingView } from "@/types/backend";

export const TRACK_LABEL: Record<RecordingTrack, string> = { mic: "麥克風", system: "系統音訊" };

/** Select value for a device choice; "none" = do not record the track. */
export type ChoiceKey = "none" | "default" | `id:${string}`;

export function choiceKey(c: DeviceChoice | null): ChoiceKey {
  if (!c) return "none";
  return c.kind === "default" ? "default" : `id:${c.id}`;
}

export function choiceFromKey(k: string): DeviceChoice | null {
  if (k === "none") return null;
  if (k.startsWith("id:")) return { kind: "id", id: k.slice(3) };
  return { kind: "default" };
}

/** A stored setting, or the Windows default when missing or malformed. */
export function choiceFromSetting(v: unknown): DeviceChoice | null {
  if (v === null) return null;
  if (typeof v === "object" && v && "kind" in v) {
    const o = v as { kind: unknown; id?: unknown };
    if (o.kind === "id" && typeof o.id === "string" && o.id) return { kind: "id", id: o.id };
  }
  return { kind: "default" };
}

/** A chosen device that is no longer plugged in falls back to the default. */
export function availableChoice(c: DeviceChoice | null, track: RecordingTrack, devices: DeviceList | null): DeviceChoice | null {
  if (!c || c.kind === "default" || !devices) return c;
  const list = track === "mic" ? devices.microphones : devices.outputs;
  return list.some((d) => d.id === c.id) ? c : { kind: "default" };
}

export const METER_FLOOR_DB = -60;

export function toDb(v: number): number {
  return v > 0 ? 20 * Math.log10(v) : -Infinity;
}

/** 0..100 on a dBFS scale from METER_FLOOR_DB to 0. */
export function meterPercent(v: number): number {
  const db = toDb(v);
  if (!Number.isFinite(db) || db <= METER_FLOOR_DB) return 0;
  return Math.min(100, ((db - METER_FLOOR_DB) / -METER_FLOOR_DB) * 100);
}

export const CLIP_LEVEL = 0.99;

/** Below this peak the track is digitally silent (about -80 dBFS). */
export const SILENT_PEAK = 1e-4;
const SILENT_MS = 30_000;
/** With only system audio enabled, the other side may simply be quiet for a while. */
const SYSTEM_ONLY_SILENT_MS = 5 * 60_000;

/** Recorded time each track last had any signal. */
export type LastHeard = Partial<Record<RecordingTrack, number>>;

export function updateLastHeard(prev: LastHeard, view: RecordingView): LastHeard {
  const next = { ...prev };
  for (const t of view.tracks) {
    if (next[t.track] === undefined) next[t.track] = 0;
    if (t.peak > SILENT_PEAK) next[t.track] = view.recordedMs;
  }
  return next;
}

export function silenceWarnings(lastHeard: LastHeard, view: RecordingView): string[] {
  const { paused, recordedMs, tracks } = view;
  const [firstTrack] = tracks;
  if (paused || !firstTrack) return [];
  const onlySystem = tracks.length === 1 && firstTrack.track === "system";
  const threshold = onlySystem ? SYSTEM_ONLY_SILENT_MS : SILENT_MS;
  const allSilent = tracks.every(({ track }) => recordedMs - (lastHeard[track] ?? recordedMs) >= threshold);
  if (!allSilent) return [];

  const source = tracks.length === 1 ? TRACK_LABEL[firstTrack.track] : "麥克風和系統音訊";
  const duration = onlySystem ? "5 分鐘" : "30 秒";
  return [`${source}已連續 ${duration}沒有聲音，請檢查是否靜音或選錯裝置。`];
}

/** Whole hours that fit in `free` bytes, for the "about N hours" hint. */
export function hoursLeft(freeBytes: number | null, bytesPerHour: number): number | null {
  if (freeBytes == null || bytesPerHour <= 0) return null;
  return Math.max(0, freeBytes / bytesPerHour);
}

/** Raw chunk size for one 48 kHz stereo 16-bit track. */
export const TYPICAL_TRACK_BYTES_PER_HOUR = 48_000 * 2 * 2 * 3600;
