-- Recording sessions (F-04). A session writes WAV chunks under
-- meetings/<meeting_id>/recording/ while it runs; the meetings row is only
-- created when the recording is finalized, so half-finished recordings never
-- show up in history, search or statistics.
CREATE TABLE recording_sessions (
  id                  TEXT PRIMARY KEY,
  meeting_id          TEXT NOT NULL,                  -- reserved id; the meetings row comes at finalize
  status              TEXT NOT NULL CHECK (status IN
                        ('recording','paused','finalizing','done','interrupted','discarded','failed')),
  mic_device          TEXT,                           -- JSON {id,name}; NULL = track not recorded
  system_device       TEXT,
  started_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  ended_at            TEXT,
  recorded_ms         INTEGER NOT NULL DEFAULT 0,     -- pauses excluded
  events_json         TEXT,                           -- pauses, device loss, gaps, overruns
  error_code          TEXT,
  error_message       TEXT,
  updated_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
CREATE INDEX idx_recording_status ON recording_sessions(status);

CREATE TABLE recording_chunks (
  session_id   TEXT NOT NULL REFERENCES recording_sessions(id) ON DELETE CASCADE,
  track        TEXT NOT NULL CHECK (track IN ('mic','system')),
  seq          INTEGER NOT NULL,
  path         TEXT NOT NULL,                         -- relative to the data dir
  sample_rate  INTEGER NOT NULL,
  channels     INTEGER NOT NULL,
  start_frame  INTEGER NOT NULL,                      -- first frame of the chunk within its track
  frames       INTEGER,                               -- set when closed; NULL = not closed cleanly
  PRIMARY KEY (session_id, track, seq)
);
