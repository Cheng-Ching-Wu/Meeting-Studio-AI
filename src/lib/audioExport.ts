// Helpers for the "下載音檔" dialog (docs/AUDIO_DOWNLOAD_PLAN.md).

import type { AudioExportContent, AudioExportFormat, AudioExportOptions, AudioFileInfo } from "@/types/backend";

export const AUDIO_FORMATS: { value: AudioExportFormat; label: string; hint: string }[] = [
  { value: "original", label: "原始格式", hint: "直接複製，不損失品質" },
  { value: "mp3", label: "MP3", hint: "幾乎所有裝置與程式都能播放" },
  { value: "m4a", label: "M4A（AAC）", hint: "同樣音質下檔案較小" },
];

export const AUDIO_BITRATES: { value: number; label: string }[] = [
  { value: 128, label: "標準（128 kbps）" },
  { value: 192, label: "高（192 kbps）" },
];

export const DEFAULT_BITRATE = 128;

/** The choices this meeting has: the whole meeting, separate tracks, or both. */
export function contentChoices(o: AudioExportOptions): AudioExportContent[] {
  const out: AudioExportContent[] = [];
  if (o.full) out.push("full");
  if (o.tracks.length) out.push("tracks");
  return out;
}

export function filesFor(o: AudioExportOptions, content: AudioExportContent): AudioFileInfo[] {
  return content === "full" ? (o.full ? [o.full] : []) : o.tracks;
}

export function outputExtension(file: AudioFileInfo, format: AudioExportFormat): string {
  return format === "original" ? file.extension : format;
}

export function outputName(file: AudioFileInfo, format: AudioExportFormat): string {
  return `${file.stem}.${outputExtension(file, format)}`;
}

/** The size a file will have: its own when copied, bitrate × length when converted. */
export function estimatedBytes(file: AudioFileInfo, format: AudioExportFormat, kbps: number): number | null {
  if (format === "original") return file.sizeBytes;
  return file.durationMs === null ? null : Math.round((file.durationMs / 1000) * kbps * 125);
}

/** All files together; null when any size is unknown. */
export function totalBytes(files: AudioFileInfo[], format: AudioExportFormat, kbps: number): number | null {
  let sum = 0;
  for (const f of files) {
    const b = estimatedBytes(f, format, kbps);
    if (b === null) return null;
    sum += b;
  }
  return sum;
}

/** "FLAC" from the extension, for showing what "original" means. */
export function formatLabel(file: AudioFileInfo): string {
  return file.extension.toUpperCase();
}
