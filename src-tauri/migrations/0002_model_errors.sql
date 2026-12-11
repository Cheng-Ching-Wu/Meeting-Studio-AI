-- Why a model is in the 'error' state, shown to the user (codes as in
-- docs/IPC_PROTOCOL.md / models). Never contains credentials.
ALTER TABLE models ADD COLUMN last_error_code TEXT;
ALTER TABLE models ADD COLUMN last_error_message TEXT;
-- Bytes already on disk for a paused download, so the UI can show progress
-- without touching the file system.
ALTER TABLE models ADD COLUMN downloaded_bytes INTEGER;
