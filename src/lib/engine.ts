// Reading the engine's compatibility probe. Decisions come from measured
// results only: a GPU counts as usable when a verified CUDA matmul passed and
// CTranslate2 (the ASR backend) can see it. The GPU name is never used.

import type { CudaDeviceProbe, ProbeReport } from "@/types/backend";

export function gpuUsable(probe: ProbeReport, device: CudaDeviceProbe): boolean {
  const ct2Count = probe.ctranslate2.cudaDeviceCount ?? 0;
  return device.matmul.ok && device.index < ct2Count;
}

export type ComputeVerdict =
  | { kind: "gpu"; device: CudaDeviceProbe }
  | { kind: "cpu"; reason: "noCuda" | "gpuFailed" }
  | { kind: "none" };

/** The best device this machine passed a real test on. */
export function computeVerdict(probe: ProbeReport | null): ComputeVerdict {
  if (!probe) return { kind: "none" };
  const usable = probe.cudaDevices.filter((d) => gpuUsable(probe, d));
  // Most free memory first: that is what limits which models fit.
  usable.sort((a, b) => (b.freeMemory ?? b.totalMemory) - (a.freeMemory ?? a.totalMemory));
  const best = usable[0];
  if (best) return { kind: "gpu", device: best };
  if (probe.cpu.matmul.ok) return { kind: "cpu", reason: probe.cudaDevices.length ? "gpuFailed" : "noCuda" };
  return { kind: "none" };
}

/** NVML reports "GPU-<uuid>", torch the bare uuid. */
export function sameGpu(nvmlUuid: string | null | undefined, torchUuid: string | null | undefined): boolean {
  if (!nvmlUuid || !torchUuid) return false;
  const norm = (u: string) => u.toLowerCase().replace(/^gpu-/, "");
  return norm(nvmlUuid) === norm(torchUuid);
}
