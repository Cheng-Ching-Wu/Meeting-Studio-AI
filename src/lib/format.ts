// Display formatting. Unknown values render as 「無法偵測」 rather than a guess.

export const UNKNOWN = "無法偵測";

export function formatBytes(bytes: number | null | undefined, digits = 1): string {
  if (bytes == null || !Number.isFinite(bytes) || bytes < 0) return UNKNOWN;
  const units = ["B", "KB", "MB", "GB", "TB"];
  let v = bytes;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${i === 0 ? v : v.toFixed(digits)} ${units[i]}`;
}

/** 1:02:03 for long values, 02:03 otherwise. */
export function formatClock(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const mm = String(m).padStart(2, "0");
  const ss = String(s).padStart(2, "0");
  return h > 0 ? `${h}:${mm}:${ss}` : `${mm}:${ss}`;
}

/** 「2 小時 5 分」 style for summaries such as total recorded time. */
export function formatDurationLong(ms: number): string {
  const totalMin = Math.round(Math.max(0, ms) / 60000);
  const h = Math.floor(totalMin / 60);
  const m = totalMin % 60;
  if (h === 0) return `${m} 分鐘`;
  return m === 0 ? `${h} 小時` : `${h} 小時 ${m} 分`;
}

export function orUnknown<T>(v: T | null | undefined, f: (x: T) => string = String): string {
  return v == null || v === "" ? UNKNOWN : f(v);
}

/** 01:02.3 / 1:02:03.4: a time to tenths of a second, for editing. */
export function formatClockPrecise(ms: number): string {
  const tenths = Math.max(0, Math.round(ms / 100));
  return `${formatClock(Math.floor(tenths / 10) * 1000)}.${tenths % 10}`;
}

/** 「1:02.5」「01:02:03」「75.2」 → milliseconds, or null when it is not a time. */
export function parseClock(text: string): number | null {
  const parts = text.trim().split(":");
  if (parts.length > 3 || parts.some((p) => !/^\d+(\.\d+)?$/.test(p))) return null;
  // Only the last part may have a fraction; minutes and seconds stay under 60.
  if (parts.slice(0, -1).some((p) => p.includes("."))) return null;
  const nums = parts.map(Number);
  if (nums.slice(1).some((n) => n >= 60)) return null;
  const seconds = nums.reduce((acc, n) => acc * 60 + n, 0);
  return Math.round(seconds * 1000);
}
