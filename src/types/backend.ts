// Mirrors of the Rust types returned by Tauri commands (src-tauri/src).
// Keep in sync with the serde definitions; fields that the backend could not
// detect are null and must be rendered as 「無法偵測」, never guessed.

export interface AppError {
  code: string;
  message: string;
}

export interface AppInfo {
  version: string;
  schemaVersion: number;
  dataDir: string;
  database: string;
  meetingsDir: string;
  modelsDir: string;
  logsDir: string;
  dataFreeBytes: number | null;
}

export type AppFolder = "data" | "meetings" | "models" | "logs";

export type FfmpegSource = "override" | "bundled" | "development" | "systemPath";
export type FfmpegStatus =
  | { state: "ready"; version: string; dir: string; source: FfmpegSource }
  | { state: "notFound"; message: string }
  | { state: "broken"; dir: string; source: FfmpegSource; message: string };

export interface OsInfo {
  caption: string | null;
  version: string | null;
  build: string | null;
  architecture: string | null;
}

export interface CpuInfo {
  name: string | null;
  manufacturer: string | null;
  cores: number | null;
  logicalProcessors: number | null;
}

export interface MemoryInfo {
  totalBytes: number;
  availableBytes: number;
}

export type GpuVendor = "nvidia" | "amd" | "intel" | "microsoft" | "qualcomm" | "other";

export interface GpuInfo {
  name: string;
  vendor: GpuVendor;
  vendorId: number;
  deviceId: number;
  luid: string;
  dedicatedVideoMemory: number;
  sharedSystemMemory: number;
  driverVersion: string | null;
  driverDate: string | null;
}

export interface NvidiaDevice {
  index: number;
  name: string | null;
  uuid: string | null;
  pciBusId: string | null;
  architecture: string | null;
  computeCapability: string | null;
  memoryTotal: number | null;
  memoryUsed: number | null;
  memoryFree: number | null;
}

export interface NvidiaInfo {
  driverVersion: string | null;
  cudaDriverVersion: string | null;
  devices: NvidiaDevice[];
}

export interface DiskInfo {
  root: string;
  totalBytes: number;
  freeBytes: number;
}

export interface HardwareReport {
  os: OsInfo | null;
  cpu: CpuInfo | null;
  memory: MemoryInfo | null;
  gpus: GpuInfo[];
  nvidia: NvidiaInfo | null;
  disks: DiskInfo[];
  errors: string[];
  detectedAt: string;
  elapsedMs: number;
}

export interface GpuMemory {
  index: number;
  used: number;
  total: number;
}

export interface ResourceUsage {
  memory: MemoryInfo | null;
  gpuMemory: GpuMemory[];
}

export interface OllamaModel {
  name: string;
  size: number;
  details: { parameterSize: string | null; quantizationLevel: string | null } | null;
}

export type OllamaStatus =
  | { state: "running"; version: string; models: OllamaModel[] }
  | { state: "notRunning"; message: string };

export interface OverviewStats {
  meetingCount: number;
  totalDurationMs: number;
  activeJobs: number;
  summarizedCount: number;
}

export interface EngineInfo {
  engineVersion: string;
  protocolVersion: number;
  python: string;
  executable: string;
  packages: Record<string, string | null>;
}

export type EngineState =
  | { state: "notInstalled"; message: string }
  | { state: "stopped" }
  | { state: "starting" }
  | { state: "ready"; info: EngineInfo }
  | { state: "failed"; message: string };

export interface MatmulCheck {
  ok: boolean;
  maxAbsError: number | null;
  elapsedMs: number | null;
  dtype: string | null;
  error: string | null;
}

export interface CudaDeviceProbe {
  index: number;
  name: string;
  uuid: string | null;
  computeCapability: string;
  totalMemory: number;
  freeMemory: number | null;
  binaryCompatible: boolean;
  matmul: MatmulCheck;
}

export interface ProbeReport {
  torch: { version: string; cudaBuild: string | null; cudnn: number | null; cudaAvailable: boolean; archList: string[] };
  cudaDevices: CudaDeviceProbe[];
  cpu: { threads: number; matmul: MatmulCheck };
  ctranslate2: {
    version: string | null;
    cudaDeviceCount: number | null;
    cpuComputeTypes: string[];
    cudaComputeTypes: string[][];
    error: string | null;
  };
  timings: { importTorchMs: number; totalMs: number };
  probedAt: string | null;
}

export interface EngineStatus {
  engine: EngineState;
  probe: ProbeReport | null;
}

export type ModelKind = "asr" | "diarization" | "alignment" | "vad" | "summary";
export type ModelProvider = "huggingface" | "ollama" | "bundled";
export type ModelStatus = "notDownloaded" | "downloading" | "paused" | "ready" | "error" | "bundled" | "unavailable";

export interface ModelRequirements {
  vramBytes: number;
  ramBytes: number;
  /** False when the figures are estimates, not measurements. */
  measured: boolean;
}

export interface LoadTestResult {
  ok: boolean;
  kind: string;
  device: "cuda" | "cpu";
  deviceName: string | null;
  computeType: string | null;
  loadMs: number;
  runMs: number;
  audioSeconds: number;
  vramUsedBytes: number | null;
  testedAt: string;
}

export interface ModelView {
  id: string;
  kind: ModelKind;
  name: string;
  description: string;
  provider: ModelProvider;
  source: string;
  license: string;
  gated: boolean;
  language: string | null;
  requirements: ModelRequirements;
  pageUrl: string | null;
  status: ModelStatus;
  sizeBytes: number | null;
  downloadedBytes: number | null;
  revision: string | null;
  path: string | null;
  isDefault: boolean;
  loadTest: LoadTestResult | null;
  lastError: { code: string; message: string } | null;
}

export type ModelEvent =
  | { type: "progress"; id: string; downloadedBytes: number; totalBytes: number; bytesPerSec: number }
  | { type: "changed"; id: string };

export type JobKind = "import" | "transcribe" | "diarize" | "summarize" | "model_download" | "export" | "backup";
export type JobStatus = "queued" | "running" | "paused" | "succeeded" | "failed" | "cancelled" | "interrupted";

export interface JobView {
  id: string;
  kind: JobKind;
  status: JobStatus;
  /** Machine stage key (e.g. "download", "verify"); labelled in the UI. */
  stage: string | null;
  /** 0..1, or null when the work cannot be measured. */
  progress: number | null;
  meetingId: string | null;
  modelId: string | null;
  errorCode: string | null;
  errorMessage: string | null;
  attempts: number;
  createdAt: string;
  startedAt: string | null;
  finishedAt: string | null;
}

export type JobEvent = { type: "changed"; job: JobView };

// -- Meetings: import and transcription (src-tauri/src/meetings) ------------

export type MeetingLanguage = "auto" | "zh" | "en" | "ja" | "ko" | "zh-en";

export type SpeakerHint =
  | { mode: "auto" }
  | { mode: "exact"; count: number }
  | { mode: "range"; min: number | null; max: number | null };

/** What a picked file contains, read before import. */
export interface AudioInspection {
  fileName: string;
  extension: string;
  sizeBytes: number;
  sha256: string;
  /** From ffprobe: decides the real format, whatever the extension says. */
  formatName: string;
  codec: string | null;
  sampleRate: number | null;
  channels: number | null;
  /** The container's claim; the decoded length is measured during transcription. */
  durationMs: number | null;
  /** Meetings that already hold a byte-identical original. */
  duplicates: { meetingId: string; title: string }[];
}

export interface TranscribeOptions {
  language: MeetingLanguage;
  /** Catalog id; the default ASR model when omitted. */
  asrModel?: string | null;
  speakers?: SpeakerHint;
  /** One channel (0-based) of a multichannel file instead of the mix. */
  channel?: number | null;
  /** Overrides the compute strategy setting. */
  device?: "cuda" | "cpu" | null;
}

export interface ImportRequest extends TranscribeOptions {
  /** Absolute path of the file the user picked. */
  path: string;
  title?: string | null;
  /** YYYY-MM-DD; today when omitted. */
  meetingDate?: string | null;
  tags?: string[];
}

export interface ImportResult {
  meetingId: string;
  job: JobView;
}

export type ThemePreference = "dark" | "light" | "system";
