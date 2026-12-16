import { createPinia } from "pinia";
import { describe, expect, it } from "vitest";
import { estimateUsd, useCloudAsrStore } from "@/stores/cloudAsr";
import type { CloudAsrProvider } from "@/types/backend";

const hour = 3_600_000;
const deepgram: CloudAsrProvider = {
  id: "deepgram",
  name: "Deepgram",
  hasKey: true,
  diarization: true,
  price: {
    model: "nova-3",
    perHour: 0.258,
    multilingualPerHour: 0.312,
    diarizationPerHour: 0,
    keytermsPerHour: 0.078,
    asOf: "2026-12-16",
    source: "https://deepgram.com/pricing",
    known: true,
  },
};

describe("cloud transcription estimates", () => {
  it("uses Deepgram's multilingual rate for mixed Chinese and English only", () => {
    expect(estimateUsd(deepgram, hour, false, "zh-en")).toBeCloseTo(0.312);
    expect(estimateUsd(deepgram, hour / 2, true, "zh-en")).toBeCloseTo(0.195);
    expect(estimateUsd(deepgram, hour, false, "zh")).toBeCloseTo(0.258);
    expect(estimateUsd(deepgram, hour, false, "auto")).toBeCloseTo(0.258);
    expect(estimateUsd(deepgram, hour, true)).toBeCloseTo(0.336);
  });

  it("uses the base rate when no multilingual rate exists and returns null for unknown prices", () => {
    const price = { ...deepgram.price, perHour: 0.36, multilingualPerHour: null };
    const compatible = { ...deepgram, id: "openai_compat", price };
    expect(estimateUsd(compatible, hour, false, "zh-en")).toBeCloseTo(0.36);
    expect(estimateUsd({ ...compatible, price: { ...price, known: false } }, hour, false, "zh-en")).toBeNull();
  });

  it("uses the given language and the dictionary setting in the store estimate", () => {
    const store = useCloudAsrStore(createPinia());
    expect(store.estimate(hour, "zh-en")).toBeNull();
    store.status = {
      cloud: true, provider: deepgram.id, providers: [deepgram], confirm: "first", confirmed: false,
      keyterms: true, autoTranscribe: true, recordingLanguage: "zh-en", autoConsent: true, compat: null,
    };
    expect(store.estimate(hour, store.status.recordingLanguage)).toBeCloseTo(0.390);
    expect(store.estimate(hour)).toBeCloseTo(0.336);
  });
});
