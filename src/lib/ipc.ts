// Typed wrappers around Tauri commands. The frontend never talks to the AI
// engine or the file system directly: everything goes through these.

import { invoke } from "@tauri-apps/api/core";
import type {
  CloudAsrCompat,
  CloudAsrStatus,
  AppError,
  AppFolder,
  AppInfo,
  AudioInspection,
  BackupInfo,
  DeletePlan,
  DeleteReport,
  DeviceChoice,
  DeviceList,
  DictionaryApply,
  DictionaryPreview,
  EngineInfo,
  EngineSetupState,
  EngineStatus,
  ExportOptions,
  ExportTemplate,
  ExportTemplateInput,
  ExportPreview,
  ExportRequest,
  AudioExportOptions,
  AudioExportRequest,
  FfmpegStatus,
  HardwareReport,
  ImportRequest,
  ImportPartsRequest,
  ImportResult,
  JobView,
  LocationRecovery,
  LocationState,
  MovePreview,
  MoveResult,
  LibraryPage,
  LibraryQuery,
  LoadTestResult,
  MeetingDetail,
  MeetingLanguage,
  MeetingSummary,
  MeetingUpdate,
  ModelView,
  MonitorFailure,
  OllamaStatus,
  OverviewStats,
  Peaks,
  ProbeReport,
  RecordingSession,
  RecordingStartRequest,
  RecordingStopReport,
  RecordingView,
  ResourceUsage,
  RestoreResult,
  RestoreState,
  RetranscribeApply,
  RetranscribePreview,
  SegmentEdit,
  SegmentSpeaker,
  SegmentsReplace,
  Speaker,
  SpeakerHint,
  SpeakerMerge,
  SpeakerUpdate,
  SummaryPreview,
  SummaryPreviewRequest,
  SummaryRequest,
  CloudSummaryConfirmation,
  ChatGptAccount,
  ChatGptModel,
  CloudSummaryModel,
  CloudSummaryModelInput,
  CloudSummaryProvider,
  CloudModelChoice,
  CloudSummaryPreview,
  SummarySectionEdit,
  SummaryTemplate,
  SummaryTemplateInput,
  SummaryVersion,
  SummaryView,
  TagCount,
  TranscribeOptions,
  Transcript,
  VersionSummary,
  VocabularyEntry,
  VocabularyImportReport,
  VocabularyInput,
  VocabularyPreview,
  WorkspaceTab,
} from "@/types/backend";

export class IpcError extends Error {
  constructor(
    public readonly code: string,
    message: string,
  ) {
    super(message);
    this.name = "IpcError";
  }
}

function isAppError(e: unknown): e is AppError {
  return typeof e === "object" && e !== null && "code" in e && "message" in e;
}

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(cmd, args);
  } catch (e) {
    if (isAppError(e)) throw new IpcError(e.code, e.message);
    throw new IpcError("IPC_FAILED", typeof e === "string" ? e : "與應用程式核心的連線失敗");
  }
}

/** True when running inside the Tauri shell (false in a plain browser / unit tests). */
export function inTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export const ipc = {
  appInfo: () => call<AppInfo>("app_info"),
  openFolder: (which: AppFolder) => call<void>("open_folder", { which }),
  ffmpegStatus: () => call<FfmpegStatus>("ffmpeg_status"),
  hardwareDetect: () => call<HardwareReport>("hardware_detect"),
  hardwareUsage: () => call<ResourceUsage>("hardware_usage"),
  settingsGetAll: () => call<Record<string, unknown>>("settings_get_all"),
  settingsSet: (key: string, value: unknown) => call<void>("settings_set", { key, value }),
  ollamaStatus: () => call<OllamaStatus>("ollama_status"),
  ollamaGenerationTest: (id: string) => call<JobView>("ollama_generation_test", { id }),
  overviewStats: () => call<OverviewStats>("overview_stats"),
  backupSuggestedName: () => call<string>("backup_suggested_name"),
  backupStart: (path: string) => call<JobView>("backup_start", { path }),
  /** Checks a backup's manifest without unpacking it. */
  backupInspect: (path: string) => call<BackupInfo>("backup_inspect", { path }),
  /** Unpacks and verifies; the data is replaced at the next start. */
  restoreStart: (path: string) => call<JobView>("restore_start", { path }),
  restoreState: () => call<RestoreState>("restore_state"),
  restoreCancel: () => call<void>("restore_cancel"),
  restoreResultTake: () => call<RestoreResult | null>("restore_result_take"),
  appRestart: () => call<void>("app_restart"),
  locationState: () => call<LocationState>("location_state"),
  /** Size, free space and warnings for a folder picked for the move. */
  locationCheck: (path: string) => call<MovePreview>("location_check", { path }),
  /** Copies the data; the switch happens at the next start. */
  locationMoveStart: (path: string) => call<JobView>("location_move_start", { path }),
  locationMoveCancel: () => call<void>("location_move_cancel"),
  locationResultTake: () => call<MoveResult | null>("location_result_take"),
  locationDeletePrevious: () => call<void>("location_delete_previous"),
  /** Non-null when the data folder was not found at this start. */
  locationRecovery: () => call<LocationRecovery | null>("location_recovery"),
  locationRecoverUse: (path: string) => call<void>("location_recover_use", { path }),
  locationRecoverDefault: () => call<void>("location_recover_default"),
  locationRecoverRetry: () => call<void>("location_recover_retry"),
  engineStatus: () => call<EngineStatus>("engine_status"),
  engineRestart: () => call<EngineInfo>("engine_restart"),
  engineProbe: () => call<ProbeReport>("engine_probe"),
  engineSetupStatus: () => call<EngineSetupState>("engine_setup_status"),
  /** Downloads Python and the locked packages (progress as `engine://setup`). */
  engineSetupStart: () => call<void>("engine_setup_start"),
  engineSetupCancel: () => call<void>("engine_setup_cancel"),
  modelsList: () => call<ModelView[]>("models_list"),
  modelDownload: (id: string) => call<JobView>("model_download", { id }),
  modelCancel: (id: string) => call<void>("model_cancel", { id }),
  modelDelete: (id: string) => call<void>("model_delete", { id }),
  modelVerify: (id: string) => call<void>("model_verify", { id }),
  modelSetDefault: (id: string) => call<void>("model_set_default", { id }),
  modelLoadTest: (id: string, device: "cuda" | "cpu") => call<LoadTestResult>("model_load_test", { id, device }),
  hfTokenStatus: () => call<{ configured: boolean }>("hf_token_status"),
  /** Validates with Hugging Face, stores in Windows Credential Manager, returns the account name. */
  hfTokenSet: (token: string) => call<string>("hf_token_set", { token }),
  hfTokenDelete: () => call<void>("hf_token_delete"),
  cloudAsrStatus: () => call<CloudAsrStatus>("cloud_asr_status"),
  /** Checks the key with the provider, then stores it in Windows Credential Manager. */
  cloudAsrSetKey: (provider: string, key: string) => call<void>("cloud_asr_set_key", { provider, key }),
  cloudAsrTest: (provider: string) => call<void>("cloud_asr_test", { provider }),
  cloudAsrDeleteKey: (provider: string) => call<void>("cloud_asr_delete_key", { provider }),
  /** Validates and stores the OpenAI-compatible endpoint's settings. */
  cloudAsrSetCompat: (config: CloudAsrCompat) => call<void>("cloud_asr_set_compat", { config }),
  jobsList: () => call<JobView[]>("jobs_list"),
  jobCancel: (id: string) => call<void>("job_cancel", { id }),
  jobRetry: (id: string) => call<void>("job_retry", { id }),
  jobDismiss: (id: string) => call<void>("job_dismiss", { id }),
  /** Removes every succeeded, failed or cancelled job; returns how many. */
  jobsDismissFinished: () => call<number>("jobs_dismiss_finished"),
  /** Reads the file only: format, length, duplicates. */
  audioInspect: (path: string) => call<AudioInspection>("audio_inspect", { path }),
  /** Copies the file into a new meeting and queues its transcription. */
  meetingImportParts: (request: ImportPartsRequest) => call<JobView>("meeting_import_parts", { request }),
  meetingImport: (request: ImportRequest) => call<ImportResult>("meeting_import", { request }),
  /** Queue recognition for a meeting without a transcript (a finished recording). */
  /** Queues a failed cloud transcription again on this computer, with the same options. */
  meetingTranscribeLocally: (jobId: string) => call<JobView>("meeting_transcribe_locally", { jobId }),
  meetingTranscribe: (meetingId: string, options: TranscribeOptions) =>
    call<JobView>("meeting_transcribe", { meetingId, options }),
  meetingsList: (limit?: number) => call<MeetingSummary[]>("meetings_list", { limit }),
  meetingsSearch: (query: LibraryQuery) => call<LibraryPage>("meetings_search", { query }),
  tagsList: () => call<TagCount[]>("tags_list"),
  meetingSetLastTab: (meetingId: string, tab: WorkspaceTab) => call<void>("meeting_set_last_tab", { meetingId, tab }),
  meetingUpdate: (id: string, update: MeetingUpdate) => call<void>("meeting_update", { id, update }),
  meetingsSetFlags: (ids: string[], flags: { favorite?: boolean; archived?: boolean }) =>
    call<number>("meetings_set_flags", { ids, ...flags }),
  meetingsAddTags: (ids: string[], tags: string[]) => call<void>("meetings_add_tags", { ids, tags }),
  /** Returns the copy's id; audio files are shared with the original. */
  meetingDuplicate: (id: string) => call<string>("meeting_duplicate", { id }),
  meetingsDeletePreview: (ids: string[]) => call<DeletePlan>("meetings_delete_preview", { ids }),
  meetingsDelete: (ids: string[]) => call<DeleteReport>("meetings_delete", { ids }),
  exportTemplatesList: () => call<ExportTemplate[]>("export_templates_list"),
  exportTemplateSave: (input: ExportTemplateInput, id?: string) => call<ExportTemplate>("export_template_save", { input, id }),
  exportTemplateDelete: (id: string) => call<void>("export_template_delete", { id }),
  exportTemplateSetDefault: (id: string) => call<void>("export_template_set_default", { id }),
  exportTemplateImport: (path: string) => call<ExportTemplate>("export_template_import", { path }),
  exportTemplateExport: (id: string, path: string) => call<void>("export_template_export", { id, path }),
  /** Without a meeting: a made-up one. */
  exportPreview: (meetingId: string | null, options: ExportOptions) => call<ExportPreview>("export_preview", { meetingId, options }),
  exportStart: (request: ExportRequest) => call<JobView>("export_start", { request }),
  audioExportOptions: (meetingId: string) => call<AudioExportOptions>("audio_export_options", { meetingId }),
  audioExportStart: (request: AudioExportRequest) => call<JobView>("audio_export_start", { request }),
  /** Shows a finished export job's file in Explorer. */
  exportReveal: (jobId: string) => call<void>("export_reveal", { jobId }),
  meetingGet: (id: string) => call<MeetingDetail>("meeting_get", { id }),
  /** The current transcript version; null while there is none. */
  transcriptGet: (meetingId: string) => call<Transcript | null>("transcript_get", { meetingId }),
  chatgptAccounts: () => call<ChatGptAccount[]>("chatgpt_accounts"),
  chatgptSignIn: (id?: string, consent = false) => call<void>("chatgpt_sign_in", { id, consent }),
  chatgptCancelSignIn: () => call<void>("chatgpt_cancel_sign_in"),
  chatgptSelect: (id: string) => call<void>("chatgpt_select", { id }),
  chatgptSignOut: (id: string) => call<boolean>("chatgpt_sign_out", { id }),
  chatgptWelcomeSeen: (id: string) => call<void>("chatgpt_welcome_seen", { id }),
  chatgptModels: () => call<ChatGptModel[]>("chatgpt_models"),
  chatgptClearUsageLimit: (id: string) => call<void>("chatgpt_clear_usage_limit", { id }),
  cloudModelsList: () => call<CloudSummaryModel[]>("cloud_models_list"),
  cloudModelSave: (id: string | undefined, input: CloudSummaryModelInput, key: string | undefined, consent: boolean) =>
    call<CloudSummaryModel>("cloud_model_save", { id, input, key, consent }),
  cloudModelDelete: (id: string) => call<void>("cloud_model_delete", { id }),
  cloudModelTest: (id: string) => call<void>("cloud_model_test", { id }),
  // Only provider and endpoint matter for the list; the other fields are placeholders.
  cloudModelChoices: (id: string | undefined, provider: CloudSummaryProvider, endpoint: string, key: string | undefined) =>
    call<CloudModelChoice[]>("cloud_model_list_choices", {
      id, key, input: { name: "", provider, endpoint, model: "", context: 100000, output: 4096 },
    }),
  summaryCloudPreview: (request: SummaryRequest, anonymizeSpeakers: boolean) =>
    call<CloudSummaryPreview>("summary_cloud_preview", { request, anonymizeSpeakers }),
  summaryGenerate: (request: SummaryRequest, cloudConfirmation?: CloudSummaryConfirmation) =>
    call<JobView>("summary_generate", { request, cloudConfirmation }),
  summaryGet: (meetingId: string, summaryId?: string) => call<SummaryView | null>("summary_get", { meetingId, summaryId }),
  summaryVersions: (meetingId: string) => call<SummaryVersion[]>("summary_versions", { meetingId }),
  summarySectionEdit: (edit: SummarySectionEdit) => call<void>("summary_section_edit", { edit }),
  templatesList: () => call<SummaryTemplate[]>("templates_list"),
  templateSave: (input: SummaryTemplateInput, id?: string) => call<SummaryTemplate>("template_save", { input, id }),
  templateDelete: (id: string) => call<void>("template_delete", { id }),
  templateSetDefault: (id: string) => call<void>("template_set_default", { id }),
  templateImport: (path: string) => call<SummaryTemplate>("template_import", { path }),
  templateExport: (id: string, path: string) => call<void>("template_export", { id, path }),
  templatePreview: (request: SummaryPreviewRequest) => call<JobView>("template_preview", { request }),
  templatePreviewGet: (id: string) => call<SummaryPreview>("template_preview_get", { id }),
  segmentEdit: (edit: SegmentEdit) => call<void>("segment_edit", { edit }),
  /** Waveform outline; null until the audio has been decoded. */
  meetingPeaks: (meetingId: string) => call<Peaks | null>("meeting_peaks", { meetingId }),
  speakerUpdate: (update: SpeakerUpdate) => call<void>("speaker_update", { update }),
  /** Only a speaker no segment uses, in any version. */
  speakerRemove: (speakerId: string) => call<void>("speaker_remove", { speakerId }),
  speakerAdd: (meetingId: string, displayName: string | null) => call<Speaker>("speaker_add", { meetingId, displayName }),
  segmentSetSpeaker: (change: SegmentSpeaker) => call<void>("segment_set_speaker", { change }),
  /** Returns the new current version; the one before the merge is kept. */
  speakersMerge: (merge: SpeakerMerge) => call<string>("speakers_merge", { merge }),
  /** Keeps the current state as a version; editing continues in a new one. */
  versionsList: (meetingId: string) => call<VersionSummary[]>("versions_list", { meetingId }),
  transcriptGetVersion: (meetingId: string, versionId: string) =>
    call<Transcript | null>("transcript_get_version", { meetingId, versionId }),
  /** Copies an older version into a new current one; returns its id. */
  versionRestore: (meetingId: string, versionId: string) => call<string>("version_restore", { meetingId, versionId }),
  vocabularyList: () => call<VocabularyEntry[]>("vocabulary_list"),
  vocabularySave: (entry: VocabularyInput) => call<VocabularyEntry>("vocabulary_save", { entry }),
  vocabularyDelete: (ids: string[]) => call<number>("vocabulary_delete", { ids }),
  /** `path` from the open-file dialog (.csv or .json). */
  vocabularyImport: (path: string) => call<VocabularyImportReport>("vocabulary_import", { path }),
  /** `path` from the save-file dialog (.csv or .json); returns the number of entries. */
  vocabularyExport: (path: string) => call<number>("vocabulary_export", { path }),
  /** The enabled dictionary applied to `text`, as a transcription would. */
  vocabularyPreview: (text: string) => call<VocabularyPreview>("vocabulary_preview", { text }),
  /** What the current dictionary would change in a meeting's transcript. */
  dictionaryPreview: (meetingId: string) => call<DictionaryPreview>("dictionary_preview", { meetingId }),
  /** Writes the kept changes into a new version; returns its id. */
  dictionaryApply: (apply: DictionaryApply) => call<string>("dictionary_apply", { apply }),
  /** Recognise one segment's stretch again; nothing is saved (F-05). */
  segmentRetranscribe: (meetingId: string, segmentId: string, language: MeetingLanguage) =>
    call<RetranscribePreview>("segment_retranscribe", { meetingId, segmentId, language }),
  /** Replaces the segment in a new version; returns its id. */
  segmentRetranscribeApply: (apply: RetranscribeApply) => call<string>("segment_retranscribe_apply", { apply }),
  /** Queue speaker diarization again on the recognition already done (F-06). */
  meetingRediarize: (meetingId: string, speakers: SpeakerHint) => call<JobView>("meeting_rediarize", { meetingId, speakers }),
  /** Split / merge / delete / add / re-time: rows out, rows in, in one go. */
  segmentsReplace: (change: SegmentsReplace) => call<void>("segments_replace", { change }),
  transcriptCreateVersion: (meetingId: string, note: string | null) => call<string>("transcript_create_version", { meetingId, note }),
  recordingDevices: () => call<DeviceList>("recording_devices"),
  /** Live levels as `recording://monitor` events; nothing is written. */
  recordingMonitorStart: (mic: DeviceChoice | null, system: DeviceChoice | null) =>
    call<MonitorFailure[]>("recording_monitor_start", { mic, system }),
  recordingMonitorStop: () => call<void>("recording_monitor_stop"),
  recordingStart: (request: RecordingStartRequest) => call<RecordingView>("recording_start", { request }),
  recordingPause: () => call<RecordingView>("recording_pause"),
  /** Reopens devices that went away; fails (still paused) if one is missing. */
  recordingResume: () => call<RecordingView>("recording_resume"),
  recordingStop: () => call<RecordingStopReport>("recording_stop"),
  recordingStatus: () => call<RecordingView | null>("recording_status"),
  /** After the close-window confirmation. */
  recordingStopAndExit: () => call<void>("recording_stop_and_exit"),
  recordingPending: () => call<RecordingSession[]>("recording_pending"),
  /** Mix an unfinished recording into a meeting (an import job). */
  recordingFinalize: (id: string) => call<JobView>("recording_finalize", { id }),
  recordingDiscard: (id: string) => call<void>("recording_discard", { id }),
  /** Opens the mini window and minimizes the main one. */
  miniWindowShow: () => call<void>("mini_window_show"),
  /** Back to the main window, which navigates to `route` when given. */
  miniWindowExpand: (route: string | null) => call<void>("mini_window_expand", { route }),
  miniWindowClose: (restoreMain: boolean) => call<void>("mini_window_close", { restoreMain }),
  /** Content height of the mini window in CSS px; its bottom edge stays put. */
  miniWindowFit: (height: number) => call<void>("mini_window_fit", { height }),
};
