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
  /** Archived meetings are left out of every meeting figure but archivedCount. */
  meetingCount: number;
  totalDurationMs: number;
  /** Meetings dated this calendar month. */
  monthMeetingCount: number;
  monthDurationMs: number;
  summarizedCount: number;
  /** Summaries made before the transcript last changed. */
  staleSummaries: number;
  activeJobs: number;
  failedJobs: number;
  archivedCount: number;
  storage: {
    meetingsBytes: number;
    modelsBytes: number;
    databaseBytes: number;
    freeBytes: number | null;
  };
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

/** First-run installation of the engine's Python environment. */
export type EngineSetupState =
  | { state: "idle"; available: boolean }
  | { state: "running"; stage: "prepare" | "download" | "verify"; bytes: number; expectedBytes: number }
  | { state: "failed"; code: string; message: string }
  | { state: "done" };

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

/** Cloud transcription setup (`cloud_asr_status`). Keys never reach the frontend. */
/** One hour of batch audio, in US dollars, from the built-in price table. */
export interface CloudAsrPrice {
  model: string;
  perHour: number;
  multilingualPerHour: number | null;
  diarizationPerHour: number;
  keytermsPerHour: number;
  /** When the price was read (YYYY-MM-DD). */
  asOf: string;
  source: string;
  /** False for an OpenAI-compatible endpoint without a price: only the length is shown. */
  known: boolean;
}

export interface CloudAsrProvider {
  id: string;
  name: string;
  hasKey: boolean;
  price: CloudAsrPrice;
  /** Separates speakers (the OpenAI-compatible endpoint does not). */
  diarization: boolean;
}

/** An OpenAI-compatible `/audio/transcriptions` endpoint (OpenAI, Groq, a local Whisper server). */
export interface CloudAsrCompat {
  /** The API base, e.g. `https://api.openai.com/v1`. */
  endpoint: string;
  model: string;
  /** Upload limit per request; longer recordings are sent in pieces. */
  maxMb: number;
  /** What an hour costs, for the estimate; unknown when null. */
  perHour: number | null;
}

export interface CloudAsrStatus {
  /** New transcriptions run in the cloud (setting `processing.mode`; new installs default to cloud). */
  cloud: boolean;
  provider: string;
  providers: CloudAsrProvider[];
  /** "first": confirm the first upload, then only show a notice. "always": confirm every upload. */
  confirm: "first" | "always";
  confirmed: boolean;
  /** Dictionary terms are sent as key terms, which the provider prices extra. */
  keyterms: boolean;
  /** Recordings are queued for transcription as soon as they are finalized. */
  autoTranscribe: boolean;
  recordingLanguage: MeetingLanguage;
  /** The user agreed that those recordings upload without a confirmation (cloud mode only). */
  autoConsent: boolean;
  /** The OpenAI-compatible endpoint's settings, once entered. */
  compat: CloudAsrCompat | null;
}

export interface JobView {
  isPreview?: boolean;
  /** A `backup` job copying the data for a move. */
  isRelocate?: boolean;
  isMergeImport?: boolean;
  isTrackImport?: boolean;
  /** An `export` job saving the meeting's audio. */
  isAudioExport?: boolean;
  id: string;
  kind: JobKind;
  status: JobStatus;
  /** Machine stage key (e.g. "download", "verify"); labelled in the UI. */
  stage: string | null;
  /** 0..1, or null when the work cannot be measured. */
  progress: number | null;
  meetingId: string | null;
  /** The meeting's title, for labelling; null once it is gone. */
  meetingTitle: string | null;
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
  modifiedAt: string | null;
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
  autoSummary?: SummaryOptions;
  /** Cloud or local for this meeting only; the `processing.mode` setting when omitted. */
  engine?: "cloud" | "local" | null;
}

export interface ImportRequest extends TranscribeOptions {
  /** Absolute path of the file the user picked. */
  path: string;
  title?: string | null;
  /** YYYY-MM-DD; today when omitted. */
  meetingDate?: string | null;
  tags?: string[];
}

/** How the files of one meeting are stored: one merged file, or each as its own track. */
export type ImportLayout = "merged" | "tracks";

export interface ImportPartsRequest extends Omit<ImportRequest, "path"> {
  paths: string[];
  layout?: ImportLayout;
}

export interface ImportResult {
  meetingId: string;
  job: JobView;
}

export type TranscriptStatus = "none" | "queued" | "processing" | "done" | "failed";

export interface MeetingSummary {
  id: string;
  title: string;
  /** YYYY-MM-DD */
  meetingDate: string;
  /** Decoded length once transcription has started; the header's claim before. */
  durationMs: number | null;
  transcriptStatus: TranscriptStatus;
  createdAt: string;
  tags: string[];
  summaryStatus: SummaryStatus;
  isFavorite: boolean;
  isArchived: boolean;
  /** The workspace tab last open. */
  lastTab: WorkspaceTab;
  notes: string | null;
}

export interface MeetingUpdate {
  title: string;
  /** YYYY-MM-DD */
  meetingDate: string;
  tags: string[];
  notes: string | null;
}

export interface PlannedFile {
  /** Relative to the data folder. */
  path: string;
  sizeBytes: number;
}

export interface DeletePlan {
  meetingCount: number;
  titles: string[];
  files: PlannedFile[];
  totalBytes: number;
  /** Files kept because a duplicate still uses them. */
  sharedKept: number;
  /** Titles with a queued or running job: they cannot be deleted yet. */
  busy: string[];
}

export interface DeleteReport {
  deleted: number;
  filesRemoved: number;
  /** Could not be removed now; retried at the next start. */
  filesPending: number;
}

export type SummaryStatus = "none" | "queued" | "processing" | "done" | "failed" | "stale";
export type WorkspaceTab = "transcript" | "summary";

export interface LibraryQuery {
  text?: string;
  /** Inclusive, YYYY-MM-DD. */
  dateFrom?: string;
  dateTo?: string;
  /** A meeting must carry every tag listed. */
  tags?: string[];
  transcriptStatus?: TranscriptStatus[];
  summaryStatus?: SummaryStatus[];
  favoriteOnly?: boolean;
  archived?: "exclude" | "only" | "include";
  sort?: "dateDesc" | "dateAsc" | "title";
  limit?: number;
}

export interface SearchHit {
  source: "title" | "segment" | "summary";
  /** Matching rows in the meeting: title, current segments and current summary. */
  count: number;
  /** One line around the first match, with … where it was cut. */
  snippet: string;
  segmentId: string | null;
  startMs: number | null;
}

export interface LibraryItem extends MeetingSummary {
  /** Speakers with at least one segment in the current version. */
  speakerCount: number;
  summaryPreview: string | null;
  hit: SearchHit | null;
}

export interface LibraryPage {
  items: LibraryItem[];
  /** Matches before the limit. */
  total: number;
}

export interface TagCount {
  name: string;
  count: number;
}

export type SummaryDetailLevel = "brief" | "standard" | "detailed";

export interface SummaryOptions {
  modelId: string;
  detailLevel: SummaryDetailLevel;
  templateId?: string;
}

export interface SummaryTemplateSection {
  key: string;
  title: string;
  instruction: string;
}

export interface SummaryTemplateInput {
  name: string;
  description: string;
  detailLevel: SummaryDetailLevel;
  sections: SummaryTemplateSection[];
}

export interface SummaryTemplate extends SummaryTemplateInput {
  id: string;
  isBuiltin: boolean;
  isDefault: boolean;
}

export interface SummaryPreviewRequest {
  input: SummaryTemplateInput;
  modelId: string;
  meetingId?: string;
}

export interface SummaryPreview {
  sections: SummarySection[];
  speakerNames: Record<string, string>;
}

export type CloudSummaryProvider = "open_ai" | "anthropic";

export interface CloudSummaryModelInput {
  name: string;
  provider: CloudSummaryProvider;
  endpoint: string;
  model: string;
  context: number;
  output: number;
}

/** One entry of an endpoint's model list. Sizes are known only where the provider reports them. */
export interface CloudModelChoice {
  id: string;
  name: string | null;
  context: number | null;
  output: number | null;
}

export interface CloudSummaryModel extends CloudSummaryModelInput {
  id: string;
  hasKey: boolean;
}

export interface CloudSummaryConfirmation {
  fingerprint: string;
  anonymizeSpeakers: boolean;
}

export interface ChatGptAccount {
  id: string;
  label: string;
  active: boolean;
  connected: boolean;
  planEnabled: boolean;
  limited: boolean;
  showWelcome: boolean;
}

export interface ChatGptModel {
  id: string;
  name: string;
}

export interface CloudSummaryPreview {
  accountLabel?: string;
  service: string;
  endpoint: string;
  estimatedChars: number;
  confirmation: CloudSummaryConfirmation;
}

export interface SummaryRequest extends SummaryOptions {
  meetingId: string;
  versionId: string;
}

export interface SummaryCitation {
  segmentId: string;
  startMs: number;
  endMs: number;
}

export interface SummaryVersion {
  cloudService?: string | null;
  id: string;
  versionNo: number;
  transcriptVersionNo: number | null;
  modelName: string;
  templateName: string;
  detailLevel: SummaryDetailLevel;
  createdAt: string;
  stale: boolean;
  isCurrent: boolean;
  isEdited: boolean;
}

export interface SummarySection {
  key: string;
  title: string;
  editedText?: string;
  editedSpeakerLabel?: string;
  editedSpeakerIds?: string[];
  syncSpeakers?: boolean;
  editedSpeakerNames?: Record<string, string>;
  items: SummaryItem[];
}

export interface SummaryItem {
  text: string;
  citations?: SummaryCitation[];
  speakerIds?: string[];
}

export interface SummaryView extends SummaryVersion {
  stats: { chunks: number; retries: number; discardedReferences: number; discardedItems: number };
  sections: SummarySection[];
  speakerNames: Record<string, string>;
}

export interface SummarySectionEdit {
  meetingId: string;
  summaryId: string;
  sectionKey: string;
  expectedText: string;
  expectedSpeakerIds: string[] | null;
  text: string;
  speakerIds: string[] | null;
}

export interface MeetingAudio {
  /** Absolute path; played through the asset protocol (meetings folder only). */
  path: string;
  fileName: string | null;
  codec: string | null;
  channels: number | null;
  sampleRate: number | null;
  sizeBytes: number | null;
  /** 16 kHz WAV made for recognition: a fallback the player can always open. */
  asrInputPath: string | null;
}

/** A warning the pipeline recorded with its run (codes in meetings/pipeline.rs). */
export interface PipelineWarning {
  code: string;
  message: string;
}

export interface TranscriptVersion {
  id: string;
  versionNo: number;
  source: "asr" | "manual" | "reprocess" | "rediarize" | "dictionary";
  createdAt: string;
  /** What the run used: language, model, device, per-stage numbers, warnings. */
  settings: {
    language?: { requested?: string; detected?: string | null };
    asrModel?: string;
    device?: { kind?: string; computeType?: string };
    warnings?: PipelineWarning[];
    [key: string]: unknown;
  } | null;
}

export interface AudioPart {
  partIndex: number;
  fileName: string;
  offsetMs: number | null;
  durationMs: number | null;
}

/** One file of a meeting kept as tracks. */
export interface AudioTrack {
  partIndex: number;
  /** Absolute path; played through the asset protocol (meetings folder only). */
  path: string;
  fileName: string;
  /** Start on the meeting's timeline; null until recognition has prepared the audio. */
  offsetMs: number | null;
  /** Decoded length once prepared, else the container's claim. */
  durationMs: number | null;
}

export type AudioLayout = "single" | "merged" | "tracks";

export interface MeetingDetail extends MeetingSummary {
  parts: AudioPart[];
  audioLayout: AudioLayout;
  /** Each file of a meeting kept as tracks (empty otherwise). */
  tracks: AudioTrack[];
  /** 16 kHz recognition copy, when made: the fallback for audio that will not play. */
  asrInputPath: string | null;
  language: MeetingLanguage | null;
  audio: MeetingAudio | null;
  version: TranscriptVersion | null;
}

export interface Speaker {
  id: string;
  /** A, B, C … */
  label: string;
  displayName: string | null;
  colorIndex: number;
}

export interface SegmentFlags {
  /** Sound with no recognised words: a placeholder to check by ear. */
  possibleMissed?: boolean;
  /** Why the text looks like a known recognition artefact. */
  hallucination?: string;
  aligned?: string;
  /** Recognised again on its own (F-05). */
  retranscribed?: boolean;
  [key: string]: unknown;
}

export interface Segment {
  id: string;
  seq: number;
  speakerId: string | null;
  startMs: number;
  endMs: number;
  rawText: string;
  normalizedText: string | null;
  editedText: string | null;
  avgLogprob: number | null;
  noSpeechProb: number | null;
  isOverlap: boolean;
  flags: SegmentFlags | null;
  isEdited: boolean;
}

export interface Transcript {
  versionId: string;
  speakers: Speaker[];
  segments: Segment[];
}

export interface SegmentEdit {
  segmentId: string;
  /** null goes back to the recognised text. */
  text: string | null;
}

export type VocabularyKind = "prompt" | "replace" | "protect";

export interface VocabularyEntry {
  id: string;
  kind: VocabularyKind;
  term: string;
  /** Replace rules only; "" deletes the term. */
  replacement: string | null;
  category: string | null;
  caseSensitive: boolean;
  wholeWord: boolean;
  enabled: boolean;
  note: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface VocabularyInput {
  /** Absent for a new entry. */
  id?: string;
  kind: VocabularyKind;
  term: string;
  replacement?: string | null;
  category?: string | null;
  caseSensitive?: boolean;
  wholeWord?: boolean;
  enabled?: boolean;
  note?: string | null;
}

export interface VocabularyImportReport {
  added: number;
  /** Already in the list (same kind and term). */
  duplicates: number;
  invalid: { row: number; reason: string }[];
}

export interface VocabularyPreview {
  text: string;
  /** The prompt recognition gets; null when there are no prompt terms. */
  prompt: string | null;
  promptTerms: number;
  /** How many prompt terms fit in Whisper's prompt. */
  promptUsed: number;
}

export interface DictionaryChange {
  seq: number;
  segmentId: string;
  startMs: number;
  before: string | null;
  after: string;
  /** Edited by the user: their text stays what is shown. */
  edited: boolean;
}

export interface DictionaryPreview {
  /** Apply only while this is still the current version. */
  versionId: string;
  segments: number;
  changes: DictionaryChange[];
}

/** One segment from recognising a stretch again (F-05). */
export interface NewSegment {
  startMs: number;
  endMs: number;
  rawText: string;
  normalizedText: string;
  avgLogprob: number | null;
  noSpeechProb: number | null;
  flags: SegmentFlags;
}

export interface RetranscribePreview {
  /** Apply only while this is still the current version. */
  versionId: string;
  segmentId: string;
  startMs: number;
  endMs: number;
  /** What Whisper heard when it detected the language itself. */
  language: string | null;
  modelId: string;
  segments: NewSegment[];
}

export interface RetranscribeApply {
  meetingId: string;
  versionId: string;
  segmentId: string;
  segments: NewSegment[];
}

/** Structural edit of the current version (F-08). */
export interface SegmentsReplace {
  meetingId: string;
  versionId: string;
  remove: string[];
  insert: Segment[];
}

export interface DictionaryApply {
  meetingId: string;
  versionId: string;
  changes: { seq: number; normalizedText: string }[];
}

export interface VersionSummary {
  id: string;
  versionNo: number;
  source: TranscriptVersion["source"];
  /** Says what the version was kept for (「合併講者前」). */
  note: string | null;
  createdAt: string;
  isCurrent: boolean;
  parentVersionId: string | null;
  segments: number;
  edited: number;
}

export interface SpeakerUpdate {
  speakerId: string;
  /** Empty or null shows 「講者 A」 again. */
  displayName: string | null;
  /** 0–7 */
  colorIndex?: number | null;
}

export interface SegmentSpeaker {
  segmentId: string;
  speakerId: string | null;
}

export interface SpeakerMerge {
  meetingId: string;
  from: string[];
  into: string;
}

export interface Peaks {
  perSecond: number;
  durationMs: number;
  /** Loudest sample per bucket, 0–255. */
  data: number[];
}

export type ThemePreference = "dark" | "light" | "system";

export type ExportFormat = "docx" | "md" | "txt" | "srt" | "json";

export interface ExportOptions {
  format: ExportFormat;
  /** Title, date, length, speakers, tags and notes. */
  includeInfo: boolean;
  includeSummary: boolean;
  includeTranscript: boolean;
  timestamps: boolean;
  speakers: boolean;
  /** Cited times after each summary item. */
  citations: boolean;
  /** SRT: characters per line; a cue holds two lines. */
  srtLineChars: number;
  /** The chosen template's definition; without one, the standard layout. */
  template?: ExportTemplateInput;
}

export type ExportBlockKind = "info" | "notes" | "decisions" | "summary" | "transcript" | "text";

export interface ExportTemplateInput {
  name: string;
  description: string;
  blocks: { kind: ExportBlockKind; title: string; text: string }[];
  look: "plain" | "formal";
  infoStyle: "list" | "table";
  decisionStyle: "list" | "table";
  lineStyle: "segments" | "merged" | "table";
  /** What the dialog starts with; the export follows its own options. */
  speakers: boolean;
  timestamps: boolean;
  citations: boolean;
  fontPt: number;
  pageNumbers: boolean;
}

export interface ExportTemplate extends ExportTemplateInput {
  id: string;
  isBuiltin: boolean;
  isDefault: boolean;
}

/** One piece of the exported document, for the layout preview. */
export type ExportBlock =
  | { kind: "title" | "warning"; value: string }
  | { kind: "heading"; value: { level: number; text: string } }
  | { kind: "fields" | "items" | "lines"; value: [string, string][] }
  | { kind: "text"; value: { text: string; remark: string | null } }
  | { kind: "table"; value: { head: string[]; rowNames: boolean; middle: boolean; widths: number[]; rows: string[][] } };

export interface ExportPreview {
  /** Empty for Word. */
  text: string;
  /** For Word and Markdown. */
  blocks: ExportBlock[];
  truncated: boolean;
  fileName: string;
  notes: string[];
  hasSummary: boolean;
  hasTranscript: boolean;
}

export interface ExportRequest {
  meetingId: string;
  options: ExportOptions;
  /** From the save dialog. */
  path: string;
}

// -- Downloading a meeting's audio (src-tauri/src/audio_export.rs) -------------

export type AudioExportContent = "full" | "tracks";
export type AudioExportFormat = "original" | "mp3" | "m4a";

/** One file of a meeting's audio that can be saved. */
export interface AudioFileInfo {
  /** "麥克風", "系統聲音" or "<n>_<original name>"; null for the whole meeting. */
  label: string | null;
  /** Suggested file name without the extension. */
  stem: string;
  /** The stored file's extension, lowercase. */
  extension: string;
  codec: string | null;
  sizeBytes: number | null;
  durationMs: number | null;
  /** Not where the database says, e.g. on a drive that is not connected. */
  missing: boolean;
}

export interface AudioExportOptions {
  /** Null for a meeting kept as separate tracks. */
  full: AudioFileInfo | null;
  tracks: AudioFileInfo[];
}

export interface AudioExportRequest {
  meetingId: string;
  content: AudioExportContent;
  format: AudioExportFormat;
  /** MP3 and M4A only: 128 or 192. */
  bitrateKbps?: number;
  /** full: the file from the save dialog; tracks: the chosen folder. */
  path: string;
}

export interface BackupInfo {
  createdAt: string;
  appVersion: string;
  schemaVersion: number;
  meetingCount: number;
  fileCount: number;
  totalBytes: number;
  /** Older database layout; upgraded when the app starts. */
  needsUpgrade: boolean;
}

export interface RestoreState {
  /** A verified backup waits for the restart. */
  pending: boolean;
  /** Folders holding the data from before earlier restores. */
  kept: string[];
}

export interface RestoreResult {
  ok: boolean;
  message: string;
  kept: string | null;
}

// ---- Data location ----

export interface LocationState {
  dataDir: string;
  defaultDir: string;
  isDefault: boolean;
  /** A copied move waits for the restart. */
  pendingTarget: string | null;
  /** The folder the data was moved away from, still holding its copy. */
  previous: string | null;
}

export interface MovePreview {
  target: string;
  /** What the move copies. */
  bytes: number;
  freeBytes: number | null;
  /** Allowed, but worth knowing (sync folders, network drives). */
  warnings: string[];
}

export interface MoveResult {
  ok: boolean;
  message: string;
  from: string;
  to: string;
}

/** Set when this start could not find the data folder. */
export interface LocationRecovery {
  /** What location.json names; null when it cannot be read. */
  missing: string | null;
  defaultDir: string;
}

// ---- Recording (F-04) ----

export type RecordingTrack = "mic" | "system";

/** `{ kind: "default" }` follows the Windows default device. */
export type DeviceChoice = { kind: "default" } | { kind: "id"; id: string };

export interface AudioDevice {
  id: string;
  name: string;
  isDefault: boolean;
}

export interface DeviceList {
  microphones: AudioDevice[];
  /** Playback devices; recording one captures what it plays. */
  outputs: AudioDevice[];
}

export interface RecordingStartRequest {
  /** null: do not record this track. */
  mic: DeviceChoice | null;
  system: DeviceChoice | null;
}

export interface MonitorLevel {
  track: RecordingTrack;
  deviceName: string;
  /** 0..1, since the previous event. */
  peak: number;
  rms: number;
  deviceLost: boolean;
}

export interface MonitorFailure {
  track: RecordingTrack;
  code: string;
  message: string;
}

export interface RecordingTrackStats {
  frames: number;
  filledFrames: number;
  gaps: number;
  overlaps: number;
  chunks: number;
}

export interface RecordingTrackStatus {
  track: RecordingTrack;
  device: AudioDevice;
  sampleRate: number;
  channels: number;
  peak: number;
  rms: number;
  stats: RecordingTrackStats;
  droppedPackets: number;
  xruns: number;
  deviceLost: boolean;
  realtimeDenied: boolean;
  error: string | null;
}

export interface LostTrack {
  track: RecordingTrack;
  deviceName: string;
  followsDefault: boolean;
}

export interface RecordingInterruption {
  tracks: LostTrack[];
  message: string;
}

export interface RecordingView {
  sessionId: string;
  startedAt: string;
  paused: boolean;
  /** Pauses excluded. */
  recordedMs: number;
  tracks: RecordingTrackStatus[];
  interruption: RecordingInterruption | null;
  diskFreeBytes: number | null;
  diskLow: boolean;
  bytesPerHour: number;
}

export interface RecordingTrackReport {
  track: RecordingTrack;
  device: AudioDevice;
  summary: { recordedNs: number; sampleRate: number; channels: number; stats: RecordingTrackStats } | null;
  droppedPackets: number;
  xruns: number;
  deviceLost: boolean;
  realtimeDenied: boolean;
  error: string | null;
}

export interface RecordingStopReport {
  sessionId: string;
  recordedMs: number;
  tracks: RecordingTrackReport[];
  reason: string | null;
  /** The finalize job (mix and create the meeting); null when it could not be queued. */
  job: JobView | null;
}

export interface RecordingNotice {
  kind: string;
  message: string;
  report: RecordingStopReport;
}

/** An unfinished (stopped or interrupted) recording. */
export interface RecordingSession {
  id: string;
  meetingId: string;
  status: string;
  startedAt: string;
  recordedMs: number;
  /** Why the last finalize attempt failed. */
  errorMessage: string | null;
}
