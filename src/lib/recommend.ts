// Which model to use on this machine, from measured facts only: the
// compatibility probe, memory free right now, and the requirements measured
// in Phase 0 (src-tauri/src/models/catalog.rs). Models load one stage at a
// time, so each is compared against free memory on its own.

import type { ComputeVerdict } from "@/lib/engine";
import { formatBytes } from "@/lib/format";
import type { ModelKind, ModelView } from "@/types/backend";

/** Room left for the allocator, other programs and longer audio. */
export const VRAM_HEADROOM = 500_000_000;

export interface Recommendation {
  id: string;
  device: "cuda" | "cpu";
  reason: string;
}

export interface Resources {
  verdict: ComputeVerdict;
  /** Free VRAM on the verified GPU now, if known. */
  freeVram: number | null;
  /** Available system RAM now, if known. */
  freeRam: number | null;
}

// Same units as everywhere else in the UI (1024-based).
const gb = (n: number) => formatBytes(n);

function fits(m: ModelView, free: number | null): boolean {
  return free !== null && free >= m.requirements.vramBytes + VRAM_HEADROOM;
}

/** Best model per kind (per language for alignment), or nothing if none applies. */
export function recommend(models: ModelView[], res: Resources): Map<string, Recommendation> {
  const out = new Map<string, Recommendation>();
  // Without a probe nothing is known about this machine yet: say nothing
  // rather than guess "CPU" and be wrong for a machine with a good GPU.
  if (res.verdict.kind === "none") return out;
  const byId = (id: string) => models.find((m) => m.id === id);
  const gpu = res.verdict.kind === "gpu";
  const free = gpu ? res.freeVram : null;

  // ASR: Large-v3 is clearly better on real Mandarin meetings (Phase 0 4.15).
  const large = byId("asr-large-v3");
  const turbo = byId("asr-large-v3-turbo");
  const small = byId("asr-small");
  if (gpu && large && fits(large, free)) {
    out.set("asr", { id: large.id, device: "cuda", reason: `可用顯示記憶體 ${gb(free!)}，足以執行辨識品質最好的模型` });
  } else if (gpu && turbo && fits(turbo, free)) {
    out.set("asr", {
      id: turbo.id,
      device: "cuda",
      reason: `可用顯示記憶體 ${gb(free!)}，不足以執行 Large-v3（約需 ${gb(large ? large.requirements.vramBytes + VRAM_HEADROOM : 0)}）`,
    });
  } else if (turbo && (res.freeRam === null || res.freeRam >= 2_000_000_000)) {
    out.set("asr", {
      id: turbo.id,
      device: "cpu",
      reason: gpu ? "目前顯示記憶體不足，改用 CPU（速度較慢）" : "沒有通過測試的 GPU，使用 CPU（2 小時會議約 35 分鐘）",
    });
  } else if (small) {
    out.set("asr", { id: small.id, device: gpu && fits(small, free) ? "cuda" : "cpu", reason: "可用記憶體偏少，使用最小的模型" });
  }

  const diar = byId("diarization-community-1");
  if (diar) {
    const onGpu = gpu && fits(diar, free);
    out.set("diarization", { id: diar.id, device: onGpu ? "cuda" : "cpu", reason: onGpu ? "在 GPU 上執行" : "在 CPU 上執行" });
  }

  for (const m of models.filter((x) => x.kind === "alignment")) {
    const onGpu = gpu && fits(m, free);
    out.set(`alignment:${m.language}`, { id: m.id, device: onGpu ? "cuda" : "cpu", reason: "依會議語言使用" });
  }

  // Summary: 8B only when it fits entirely; partial offload ran at 1/4 speed (4.12).
  const q8 = byId("summary-qwen3-8b");
  const q4 = byId("summary-qwen3-4b");
  if (gpu && q8 && fits(q8, free)) {
    out.set("summary", { id: q8.id, device: "cuda", reason: `可用顯示記憶體 ${gb(free!)}，可完整載入 8B，摘要品質較好` });
  } else if (q4) {
    out.set("summary", {
      id: q4.id,
      device: gpu ? "cuda" : "cpu",
      // A one-hour synthetic test: 4B filed 2 of 12 confirmed decisions elsewhere; 8B found all.
      reason: gpu
        ? `可用顯示記憶體 ${gb(free ?? 0)}，8B 無法完整載入（會慢約 4 倍）。4B 較可能漏列決議，請核對摘要`
        : "在 CPU 上執行，約 8.6 字詞/秒。4B 較可能漏列決議，請核對摘要",
    });
  }
  return out;
}

export function recommendationKey(kind: ModelKind, language: string | null): string {
  return kind === "alignment" ? `alignment:${language}` : kind;
}
