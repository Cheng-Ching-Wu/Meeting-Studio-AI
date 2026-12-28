-- Custom export templates. The built-in ones live in code, and the default
-- (which may be built in) is the setting `export.default_template`.
CREATE TABLE export_templates (
    id              TEXT PRIMARY KEY,
    definition_json TEXT NOT NULL,
    created_at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
