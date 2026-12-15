CREATE TABLE chatgpt_accounts (
  id TEXT PRIMARY KEY,
  client_id TEXT NOT NULL UNIQUE,
  subject TEXT NOT NULL,
  label TEXT NOT NULL,
  revision TEXT NOT NULL,
  active INTEGER NOT NULL DEFAULT 0 CHECK (active IN (0,1)),
  welcome_seen INTEGER NOT NULL DEFAULT 0 CHECK (welcome_seen IN (0,1)),
  limited INTEGER NOT NULL DEFAULT 0 CHECK (limited IN (0,1))
);
CREATE UNIQUE INDEX idx_chatgpt_active ON chatgpt_accounts(active) WHERE active = 1;
