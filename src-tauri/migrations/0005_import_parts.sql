ALTER TABLE meetings ADD COLUMN audio_layout TEXT NOT NULL DEFAULT 'single'
  CHECK (audio_layout IN ('single','merged','tracks'));

CREATE TABLE audio_files_new (
  id                  TEXT PRIMARY KEY,
  meeting_id          TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
  kind                TEXT NOT NULL
                        CHECK (kind IN ('original','recording_mic','recording_system','recording_mix','asr_input','import_part','import_merged')),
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
  created_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  part_index          INTEGER,
  offset_ms           INTEGER,
  CHECK ((kind = 'import_part' AND part_index IS NOT NULL AND part_index >= 1
          AND (offset_ms IS NULL OR offset_ms >= 0))
         OR (kind <> 'import_part' AND part_index IS NULL AND offset_ms IS NULL))
);
INSERT INTO audio_files_new (
  id, meeting_id, kind, path, original_filename, sha256, container, codec,
  sample_rate, channels, duration_ms, header_duration_ms, size_bytes, peaks_path, created_at
)
SELECT id, meeting_id, kind, path, original_filename, sha256, container, codec,
       sample_rate, channels, duration_ms, header_duration_ms, size_bytes, peaks_path, created_at
FROM audio_files;

DROP TABLE audio_files;
ALTER TABLE audio_files_new RENAME TO audio_files;
CREATE INDEX idx_audio_meeting ON audio_files(meeting_id);
CREATE INDEX idx_audio_sha ON audio_files(sha256);
CREATE UNIQUE INDEX idx_audio_part ON audio_files(meeting_id, part_index) WHERE kind = 'import_part';
