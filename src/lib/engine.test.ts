import { describe, expect, it } from "vitest";
import { computeVerdict, gpuUsable, probeMatchesHardware, sameGpu } from "./engine";
import type { CudaDeviceProbe, HardwareReport, NvidiaDevice, ProbeReport } from "@/types/backend";

const ok = { ok: true, maxAbsError: 0.05, elapsedMs: 0.1, dtype: "float16", error: null };
const bad = { ...ok, ok: false };

function device(index: number, free: number, matmul = ok): CudaDeviceProbe {
  return { index, name: `GPU ${index}`, uuid: null, computeCapability: "8.9", totalMemory: 8e9, freeMemory: free, binaryCompatible: true, matmul };
}

function report(devices: CudaDeviceProbe[], ct2Count: number, cpuOk = true): ProbeReport {
  return {
    torch: { version: "2.8.0", cudaBuild: "12.8", cudnn: 91002, cudaAvailable: devices.length > 0, archList: [] },
    cudaDevices: devices,
    cpu: { threads: 8, matmul: cpuOk ? ok : bad },
    ctranslate2: { version: "4.9.2", cudaDeviceCount: ct2Count, cpuComputeTypes: [], cudaComputeTypes: [], error: null },
    timings: { importTorchMs: 1, totalMs: 2 },
    probedAt: null,
  };
}

describe("computeVerdict", () => {
  it("is none before any probe", () => {
    expect(computeVerdict(null)).toEqual({ kind: "none" });
  });

  it("picks the usable GPU with the most free memory", () => {
    const v = computeVerdict(report([device(0, 2e9), device(1, 5e9)], 2));
    expect(v.kind === "gpu" && v.device.index).toBe(1);
  });

  it("does not trust a GPU whose matmul failed or that CTranslate2 cannot see", () => {
    const r = report([device(0, 5e9, bad), device(1, 4e9)], 1);
    expect(gpuUsable(r, r.cudaDevices[1]!)).toBe(false);
    expect(computeVerdict(r)).toEqual({ kind: "cpu", reason: "gpuFailed" });
  });

  it("falls back to CPU when there is no CUDA device", () => {
    expect(computeVerdict(report([], 0))).toEqual({ kind: "cpu", reason: "noCuda" });
  });
});

describe("sameGpu", () => {
  it("matches NVML and torch uuid formats", () => {
    expect(sameGpu("GPU-E40D5175-e076", "e40d5175-e076")).toBe(true);
    expect(sameGpu("GPU-a", "b")).toBe(false);
    expect(sameGpu(null, "a")).toBe(false);
  });
});

function hw(nvidiaUuids: string[] | null, vendors: string[] = ["nvidia"]): HardwareReport {
  return {
    os: null, cpu: null, memory: null, disks: [], errors: [], detectedAt: "", elapsedMs: 0,
    gpus: vendors.map((vendor) => ({ vendor })) as unknown as HardwareReport["gpus"],
    nvidia: nvidiaUuids && {
      driverVersion: null, cudaDriverVersion: null,
      devices: nvidiaUuids.map((uuid, index) => ({ index, uuid }) as NvidiaDevice),
    },
  };
}

describe("probeMatchesHardware", () => {
  const withUuid = (uuid: string) => ({ ...device(0, 4e9), uuid });
  const probe = report([withUuid("aaaa")], 1);

  it("keeps a probe of the same GPU", () => {
    expect(probeMatchesHardware(probe, hw(["GPU-AAAA"]))).toBe(true);
    expect(probeMatchesHardware(probe, null)).toBe(true);
  });

  it("drops it when the GPU was swapped, added or removed", () => {
    expect(probeMatchesHardware(probe, hw(["GPU-bbbb"]))).toBe(false);
    expect(probeMatchesHardware(probe, hw(["GPU-aaaa", "GPU-bbbb"]))).toBe(false);
    expect(probeMatchesHardware(probe, hw(null, ["intel"]))).toBe(false);
  });

  it("trusts it when NVML cannot be read, or CUDA never worked", () => {
    expect(probeMatchesHardware(probe, hw(null))).toBe(true);
    expect(probeMatchesHardware(report([], 0), hw(["GPU-aaaa"]))).toBe(true);
  });
});
