-- Meeting Studio AI — schema v1. See docs/DATABASE.md.
-- Conventions:
--   * ids are UUID v4 text; timestamps are UTC ISO-8601 text.
--   * file paths are stored relative to the app data directory.
--   * no credentials are ever stored here (Windows Credential Manager only).
--   * there is intentionally no action-item / task table (V1 scope).

CREATE TABLE app_settings (
  key         TEXT PRIMARY KEY,
  value_json  TEXT NOT NULL,
  updated_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE categories (
  id          TEXT PRIMARY KEY,
  name        TEXT NOT NULL UNIQUE COLLATE NOCASE,
  color       TEXT,
  created_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE tags (
  id          TEXT PRIMARY KEY,
  name        TEXT NOT NULL UNIQUE COLLATE NOCASE,
  created_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE meetings (
  id                    TEXT PRIMARY KEY,
  title                 TEXT NOT NULL,
  meeting_date          TEXT NOT NULL,                -- when the meeting happened
  duration_ms           INTEGER,                      -- from full decode, not the file header
  language              TEXT,                         -- requested: auto | zh | en | ja | ko | zh-en
  category_id           TEXT REFERENCES categories(id) ON DELETE SET NULL,
  transcript_status     TEXT NOT NULL DEFAULT 'none'
                          CHECK (transcript_status IN ('none','queued','processing','done','failed')),
  summary_status        TEXT NOT NULL DEFAULT 'none'
                          CHECK (summary_status IN ('none','queued','processing','done','failed','stale')),
  is_favorite           INTEGER NOT NULL DEFAULT 0 CHECK (is_favorite IN (0,1)),
  is_archived           INTEGER NOT NULL DEFAULT 0 CHECK (is_archived IN (0,1)),
  last_tab              TEXT NOT NULL DEFAULT 'transcript' CHECK (last_tab IN ('transcript','summary')),
  notes                 TEXT,
  created_at            TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  updated_at            TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
CREATE INDEX idx_meetings_date ON meetings(meeting_date DESC);
CREATE INDEX idx_meetings_flags ON meetings(is_archived, is_favorite);

CREATE TABLE meeting_tags (
  meeting_id  TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
  tag_id      TEXT NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
  PRIMARY KEY (meeting_id, tag_id)
);
CREATE INDEX idx_meeting_tags_tag ON meeting_tags(tag_id);

CREATE TABLE audio_files (
  id                  TEXT PRIMARY KEY,
  meeting_id          TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
  kind                TEXT NOT NULL
                        CHECK (kind IN ('original','recording_mic','recording_system','recording_mix','asr_input')),
  path                TEXT NOT NULL,
  original_filename   TEXT,
  sha256              TEXT,
  container           TEXT,
  codec               TEXT,
  sample_rate         INTEGER,
  channels            INTEGER,
  duration_ms         INTEGER,                        -- decoded length
  header_duration_ms  INTEGER,                        -- what the container claims (may be wrong)
  size_bytes          INTEGER,
  peaks_path          TEXT,
  created_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
CREATE INDEX idx_audio_meeting ON audio_files(meeting_id);
CREATE INDEX idx_audio_sha ON audio_files(sha256);

-- Speaker UUIDs are meaningful only inside one meeting. No voiceprints.
CREATE TABLE speakers (
  id                  TEXT PRIMARY KEY,
  meeting_id          TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
  label               TEXT NOT NULL,                  -- A, B, C ...
  display_name        TEXT,
  color_index         INTEGER NOT NULL DEFAULT 0,
  diarization_label   TEXT,                           -- e.g. SPEAKER_03, for re-runs
  created_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  updated_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  UNIQUE (meeting_id, label)
);

CREATE TABLE models (
  id                  TEXT PRIMARY KEY,
  kind                TEXT NOT NULL CHECK (kind IN ('asr','diarization','alignment','vad','summary')),
  name                TEXT NOT NULL,
  provider            TEXT NOT NULL CHECK (provider IN ('huggingface','ollama','local')),
  source              TEXT NOT NULL,                  -- repo id, ollama tag or local path
  revision            TEXT,
  license             TEXT,
  size_bytes          INTEGER,
  path                TEXT,
  status              TEXT NOT NULL DEFAULT 'not_downloaded'
                        CHECK (status IN ('not_downloaded','downloading','paused','ready','error')),
  integrity_json      TEXT,                           -- per-file hashes when the source provides them
  load_test_json      TEXT,                           -- last real load test: device, ok, timings, vram
  is_default          INTEGER NOT NULL DEFAULT 0 CHECK (is_default IN (0,1)),
  created_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  updated_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  UNIQUE (provider, source)
);

CREATE TABLE transcript_versions (
  id                  TEXT PRIMARY KEY,
  meeting_id          TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
  version_no          INTEGER NOT NULL,
  source              TEXT NOT NULL CHECK (source IN ('asr','manual','reprocess','rediarize','dictionary')),
  parent_version_id   TEXT REFERENCES transcript_versions(id) ON DELETE SET NULL,
  model_id            TEXT REFERENCES models(id) ON DELETE SET NULL,
  settings_json       TEXT,                           -- ASR / diarization settings used
  is_current          INTEGER NOT NULL DEFAULT 0 CHECK (is_current IN (0,1)),
  note                TEXT,
  created_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  UNIQUE (meeting_id, version_no)
);
CREATE UNIQUE INDEX idx_tv_current ON transcript_versions(meeting_id) WHERE is_current = 1;

CREATE TABLE transcript_segments (
  id                  TEXT PRIMARY KEY,
  version_id          TEXT NOT NULL REFERENCES transcript_versions(id) ON DELETE CASCADE,
  seq                 INTEGER NOT NULL,
  speaker_id          TEXT REFERENCES speakers(id) ON DELETE SET NULL,
  start_ms            INTEGER NOT NULL CHECK (start_ms >= 0),
  end_ms              INTEGER NOT NULL CHECK (end_ms >= start_ms),
  raw_text            TEXT NOT NULL,                  -- model output, untouched
  normalized_text     TEXT,                           -- OpenCC + dictionary
  edited_text         TEXT,                           -- user edit; wins when present
  avg_logprob         REAL,                           -- raw model scores: hints, not accuracy
  no_speech_prob      REAL,
  is_overlap          INTEGER NOT NULL DEFAULT 0 CHECK (is_overlap IN (0,1)),
  flags_json          TEXT,                           -- e.g. {"possible_missed":true,"filtered_hallucination":"..."}
  is_edited           INTEGER NOT NULL DEFAULT 0 CHECK (is_edited IN (0,1)),
  created_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  updated_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  UNIQUE (version_id, seq)
);
CREATE INDEX idx_seg_time ON transcript_segments(version_id, start_ms);
CREATE INDEX idx_seg_speaker ON transcript_segments(speaker_id);

CREATE TABLE summary_templates (
  id                  TEXT PRIMARY KEY,
  name                TEXT NOT NULL,
  description         TEXT,
  is_builtin          INTEGER NOT NULL DEFAULT 0 CHECK (is_builtin IN (0,1)),
  is_default          INTEGER NOT NULL DEFAULT 0 CHECK (is_default IN (0,1)),
  sections_json       TEXT NOT NULL,                  -- ordered [{key,title,instruction}]
  instructions        TEXT,
  detail_level        TEXT NOT NULL DEFAULT 'standard' CHECK (detail_level IN ('brief','standard','detailed')),
  created_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  updated_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
CREATE UNIQUE INDEX idx_tpl_default ON summary_templates(is_default) WHERE is_default = 1;

CREATE TABLE summaries (
  id                      TEXT PRIMARY KEY,
  meeting_id              TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
  version_no              INTEGER NOT NULL,
  transcript_version_id   TEXT REFERENCES transcript_versions(id) ON DELETE SET NULL,
  template_id             TEXT REFERENCES summary_templates(id) ON DELETE SET NULL,
  template_snapshot_json  TEXT NOT NULL,              -- editing a template never changes history
  model_name              TEXT NOT NULL,
  model_digest            TEXT,
  detail_level            TEXT,
  content_json            TEXT NOT NULL,              -- structured sections
  content_text            TEXT NOT NULL DEFAULT '',   -- plain text for search / copy
  is_edited               INTEGER NOT NULL DEFAULT 0 CHECK (is_edited IN (0,1)),
  is_stale                INTEGER NOT NULL DEFAULT 0 CHECK (is_stale IN (0,1)),
  is_current              INTEGER NOT NULL DEFAULT 0 CHECK (is_current IN (0,1)),
  generation_json         TEXT,                       -- chunks, retries, timings, warnings
  created_at              TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  updated_at              TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  UNIQUE (meeting_id, version_no)
);
CREATE UNIQUE INDEX idx_sum_current ON summaries(meeting_id) WHERE is_current = 1;

CREATE TABLE summary_sources (
  summary_id    TEXT NOT NULL REFERENCES summaries(id) ON DELETE CASCADE,
  section_key   TEXT NOT NULL,
  item_index    INTEGER NOT NULL,
  segment_id    TEXT NOT NULL REFERENCES transcript_segments(id) ON DELETE CASCADE,
  PRIMARY KEY (summary_id, section_key, item_index, segment_id)
);
CREATE INDEX idx_sumsrc_segment ON summary_sources(segment_id);

-- Two kinds kept apart on purpose: prompts bias recognition, replacements post-process text.
CREATE TABLE vocabulary (
  id              TEXT PRIMARY KEY,
  kind            TEXT NOT NULL CHECK (kind IN ('prompt','replace','protect')),
  term            TEXT NOT NULL,
  replacement     TEXT,
  category        TEXT,
  case_sensitive  INTEGER NOT NULL DEFAULT 0 CHECK (case_sensitive IN (0,1)),
  whole_word      INTEGER NOT NULL DEFAULT 0 CHECK (whole_word IN (0,1)),
  enabled         INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0,1)),
  note            TEXT,
  created_at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  updated_at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  CHECK (kind <> 'replace' OR replacement IS NOT NULL)
);
CREATE UNIQUE INDEX idx_vocab_term ON vocabulary(kind, term);

-- Background job queue (recognition, summary, downloads). Not a to-do feature.
CREATE TABLE processing_jobs (
  id                      TEXT PRIMARY KEY,
  kind                    TEXT NOT NULL
                            CHECK (kind IN ('import','transcribe','diarize','summarize','model_download','export','backup')),
  meeting_id              TEXT REFERENCES meetings(id) ON DELETE CASCADE,
  model_id                TEXT REFERENCES models(id) ON DELETE SET NULL,
  status                  TEXT NOT NULL DEFAULT 'queued'
                            CHECK (status IN ('queued','running','paused','succeeded','failed','cancelled','interrupted')),
  stage                   TEXT,
  progress                REAL CHECK (progress IS NULL OR (progress >= 0 AND progress <= 1)),  -- NULL = indeterminate
  params_json             TEXT,
  checkpoint_json         TEXT,
  error_code              TEXT,
  error_message           TEXT,
  attempts                INTEGER NOT NULL DEFAULT 0,
  created_at              TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  started_at              TEXT,
  finished_at             TEXT,
  updated_at              TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
CREATE INDEX idx_jobs_status ON processing_jobs(status, created_at);
CREATE INDEX idx_jobs_meeting ON processing_jobs(meeting_id);

CREATE TABLE job_artifacts (
  id          TEXT PRIMARY KEY,
  job_id      TEXT NOT NULL REFERENCES processing_jobs(id) ON DELETE CASCADE,
  kind        TEXT NOT NULL,
  path        TEXT,
  meta_json   TEXT,
  created_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
CREATE INDEX idx_artifacts_job ON job_artifacts(job_id);

-- Files that could not be removed when their rows were deleted; retried at startup.
CREATE TABLE pending_file_deletions (
  path        TEXT PRIMARY KEY,
  reason      TEXT,
  created_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

-- Full-text search (Phase 0: trigram works for Chinese substrings of >= 3 chars;
-- the app falls back to LIKE for shorter queries).
-- search_refs maps an indexed row to its source so updates and deletes hit an
-- index instead of scanning UNINDEXED FTS columns. FTS rowid = search_refs.id.
CREATE TABLE search_refs (
  id          INTEGER PRIMARY KEY,
  source      TEXT NOT NULL CHECK (source IN ('title','segment','summary')),
  ref_id      TEXT NOT NULL,
  meeting_id  TEXT NOT NULL,
  UNIQUE (source, ref_id)
);
CREATE INDEX idx_search_refs_meeting ON search_refs(meeting_id);
CREATE VIRTUAL TABLE search_index USING fts5(text, tokenize = 'trigram');

CREATE TRIGGER trg_meetings_ai AFTER INSERT ON meetings BEGIN
  INSERT INTO search_refs(source, ref_id, meeting_id) VALUES ('title', NEW.id, NEW.id);
  INSERT INTO search_index(rowid, text)
    VALUES ((SELECT id FROM search_refs WHERE source = 'title' AND ref_id = NEW.id), NEW.title);
END;
CREATE TRIGGER trg_meetings_au AFTER UPDATE OF title ON meetings BEGIN
  UPDATE search_index SET text = NEW.title
    WHERE rowid = (SELECT id FROM search_refs WHERE source = 'title' AND ref_id = NEW.id);
END;
CREATE TRIGGER trg_meetings_ad AFTER DELETE ON meetings BEGIN
  DELETE FROM search_index WHERE rowid IN (SELECT id FROM search_refs WHERE meeting_id = OLD.id);
  DELETE FROM search_refs WHERE meeting_id = OLD.id;
END;

CREATE TRIGGER trg_seg_ai AFTER INSERT ON transcript_segments BEGIN
  INSERT INTO search_refs(source, ref_id, meeting_id)
    SELECT 'segment', NEW.id, v.meeting_id FROM transcript_versions v WHERE v.id = NEW.version_id;
  INSERT INTO search_index(rowid, text)
    VALUES ((SELECT id FROM search_refs WHERE source = 'segment' AND ref_id = NEW.id),
            COALESCE(NEW.edited_text, NEW.normalized_text, NEW.raw_text));
END;
CREATE TRIGGER trg_seg_au AFTER UPDATE OF raw_text, normalized_text, edited_text ON transcript_segments BEGIN
  UPDATE search_index SET text = COALESCE(NEW.edited_text, NEW.normalized_text, NEW.raw_text)
    WHERE rowid = (SELECT id FROM search_refs WHERE source = 'segment' AND ref_id = NEW.id);
END;
CREATE TRIGGER trg_seg_ad AFTER DELETE ON transcript_segments BEGIN
  DELETE FROM search_index WHERE rowid = (SELECT id FROM search_refs WHERE source = 'segment' AND ref_id = OLD.id);
  DELETE FROM search_refs WHERE source = 'segment' AND ref_id = OLD.id;
END;

CREATE TRIGGER trg_sum_ai AFTER INSERT ON summaries BEGIN
  INSERT INTO search_refs(source, ref_id, meeting_id) VALUES ('summary', NEW.id, NEW.meeting_id);
  INSERT INTO search_index(rowid, text)
    VALUES ((SELECT id FROM search_refs WHERE source = 'summary' AND ref_id = NEW.id), NEW.content_text);
END;
CREATE TRIGGER trg_sum_au AFTER UPDATE OF content_text ON summaries BEGIN
  UPDATE search_index SET text = NEW.content_text
    WHERE rowid = (SELECT id FROM search_refs WHERE source = 'summary' AND ref_id = NEW.id);
END;
CREATE TRIGGER trg_sum_ad AFTER DELETE ON summaries BEGIN
  DELETE FROM search_index WHERE rowid = (SELECT id FROM search_refs WHERE source = 'summary' AND ref_id = OLD.id);
  DELETE FROM search_refs WHERE source = 'summary' AND ref_id = OLD.id;
END;
