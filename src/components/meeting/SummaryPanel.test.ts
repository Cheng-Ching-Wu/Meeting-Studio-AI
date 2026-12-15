// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { beforeEach, describe, expect, it, vi } from "vitest";
import SummaryPanel from "./SummaryPanel.vue";

const mocks = vi.hoisted(() => ({
  preview: vi.fn(),
  generate: vi.fn(),
  cloudModelsList: vi.fn(),
  chatgptModels: vi.fn(),
  templatesList: vi.fn(),
}));

vi.mock("@/lib/ipc", () => ({
  IpcError: class extends Error {},
  ipc: {
    summaryCloudPreview: mocks.preview,
    summaryGenerate: mocks.generate,
    cloudModelsList: mocks.cloudModelsList,
    chatgptModels: mocks.chatgptModels,
    templatesList: mocks.templatesList,
    summaryGet: async () => null,
    summaryVersions: async () => [],
  },
}));

vi.mock("@/stores/models", () => ({
  useModelsStore: () => ({
    summaryModels: [{ id: "ollama-qwen", name: "本機模型" }],
    defaultSummaryId: "ollama-qwen",
    refresh: vi.fn(),
  }),
}));
vi.mock("@/stores/jobs", () => ({
  useJobsStore: () => ({ jobs: [], refresh: vi.fn() }),
}));

function panel() {
  return mount(SummaryPanel, {
    props: { meetingId: "meeting", versionId: "v1", title: "週會", date: "", hasAudio: false, speakers: [] },
    global: {
      stubs: {
        Button: { template: "<button><slot /></button>" },
        Dialog: { props: ["open"], template: "<div v-if='open'><slot /></div>" },
        DialogContent: { template: "<div><slot /></div>" },
        DialogHeader: true,
        DialogTitle: true,
        DialogDescription: true,
        DialogFooter: { template: "<div><slot /></div>" },
        RouterLink: true,
      },
    },
  });
}

describe("cloud summary consent", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    mocks.chatgptModels.mockResolvedValue([{ id: "chatgpt:account:test", name: "Test ChatGPT" }]);
    mocks.cloudModelsList.mockResolvedValue([{ id: "cloud-fixture", name: "測試服務" }]);
    mocks.templatesList.mockResolvedValue([{ id: "general", name: "一般摘要", detailLevel: "standard", isDefault: true }]);
    mocks.preview.mockImplementation(async (_request, anonymizeSpeakers: boolean) => ({
      service: "測試服務", endpoint: "https://example.test/v1/chat/completions", estimatedChars: 1234,
      confirmation: { fingerprint: anonymizeSpeakers ? "masked" : "named", anonymizeSpeakers },
    }));
    mocks.generate.mockResolvedValue({});
  });

  it("only enqueues the cloud request after the displayed confirmation is accepted", async () => {
    const wrapper = panel();
    await flushPromises();
    await wrapper.get("select").setValue("cloud-fixture");
    const button = (label: string) => wrapper.findAll("button").find((item) => item.text() === label)!;
    await button("產生摘要").trigger("click");
    await flushPromises();

    expect(wrapper.text()).toContain("測試服務");
    expect(wrapper.text()).toContain("https://example.test/v1/chat/completions");
    expect(wrapper.text()).toContain("1,234");
    expect(mocks.generate).not.toHaveBeenCalled();

    await button("取消").trigger("click");
    expect(mocks.generate).not.toHaveBeenCalled();
    await button("產生摘要").trigger("click");
    await flushPromises();

    await wrapper.get("input[type='checkbox']").setValue(false);
    await flushPromises();
    await button("傳送").trigger("click");
    await flushPromises();
    expect(mocks.generate).toHaveBeenCalledExactlyOnceWith(
      { meetingId: "meeting", versionId: "v1", modelId: "cloud-fixture", detailLevel: "standard", templateId: "general" },
      { fingerprint: "named", anonymizeSpeakers: false },
    );
    wrapper.unmount();
  });

  it("requires the same confirmation when using a ChatGPT plan", async () => {
    const wrapper = panel();
    await flushPromises();
    await wrapper.get("select").setValue("chatgpt:account:test");
    expect(wrapper.text()).toContain("使用 ChatGPT 方案");
    await wrapper.findAll("button").find((item) => item.text() === "產生摘要")!.trigger("click");
    await flushPromises();
    expect(mocks.generate).not.toHaveBeenCalled();
    await wrapper.findAll("button").find((item) => item.text() === "傳送")!.trigger("click");
    await flushPromises();
    expect(mocks.generate).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ modelId: "chatgpt:account:test" }),
      { fingerprint: "masked", anonymizeSpeakers: true },
    );
    wrapper.unmount();
  });

  it("queues the local model without a cloud preview", async () => {
    const wrapper = panel();
    await flushPromises();
    await wrapper.findAll("button").find((item) => item.text() === "產生摘要")!.trigger("click");
    await flushPromises();

    expect(mocks.preview).not.toHaveBeenCalled();
    expect(mocks.generate).toHaveBeenCalledExactlyOnceWith(
      { meetingId: "meeting", versionId: "v1", modelId: "ollama-qwen", detailLevel: "standard", templateId: "general" },
      undefined,
    );
    wrapper.unmount();
  });
});
