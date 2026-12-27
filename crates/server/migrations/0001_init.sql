-- Refit initial SQLite schema (5 tables).
-- Runtime connection pragmas (applied by server on pool init):
--   PRAGMA journal_mode = WAL;
--   PRAGMA synchronous = NORMAL;
--   PRAGMA foreign_keys = ON;
--   PRAGMA busy_timeout = 5000;

-- 1. Managed Docker hosts (local daemon + remote reverse-connected agents)
CREATE TABLE IF NOT EXISTS hosts (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    name          TEXT    NOT NULL UNIQUE,
    kind          TEXT    NOT NULL CHECK (kind IN ('local', 'agent')),
    status        TEXT    NOT NULL DEFAULT 'offline' CHECK (status IN ('online', 'offline')),
    token_hash    TEXT,
    agent_version TEXT,
    last_seen_at  TEXT,
    created_at    TEXT    NOT NULL,
    updated_at    TEXT    NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_hosts_token_hash
    ON hosts(token_hash)
    WHERE token_hash IS NOT NULL;

-- 2. Managed container snapshots and per-container update policies
CREATE TABLE IF NOT EXISTS containers (
    host_id          INTEGER NOT NULL REFERENCES hosts(id) ON DELETE CASCADE,
    name             TEXT    NOT NULL,
    image            TEXT    NOT NULL,
    tag              TEXT    NOT NULL,
    current_digest   TEXT    NOT NULL DEFAULT '',
    remote_digest    TEXT,
    running          INTEGER NOT NULL DEFAULT 0 CHECK (running IN (0, 1)),
    status           TEXT    NOT NULL DEFAULT 'unknown'
                             CHECK (status IN ('up_to_date', 'update_available', 'updating', 'failed', 'unknown')),
    update_available INTEGER NOT NULL DEFAULT 0 CHECK (update_available IN (0, 1)),
    policy           TEXT    NOT NULL DEFAULT 'monitor'
                             CHECK (policy IN ('auto', 'monitor', 'ignore')),
    compose_project  TEXT,
    compose_service  TEXT,
    last_checked_at  TEXT,
    updated_at       TEXT    NOT NULL,
    PRIMARY KEY (host_id, name)
);

CREATE INDEX IF NOT EXISTS idx_containers_host_status
    ON containers(host_id, status);

CREATE INDEX IF NOT EXISTS idx_containers_host_project
    ON containers(host_id, compose_project)
    WHERE compose_project IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_containers_update_available
    ON containers(update_available)
    WHERE update_available = 1;

-- 3. Private OCI registry credentials (passwords encrypted at rest with AEAD)
CREATE TABLE IF NOT EXISTS registries (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    scope               TEXT    NOT NULL UNIQUE,
    username            TEXT    NOT NULL,
    password_ciphertext BLOB    NOT NULL,
    password_nonce      BLOB    NOT NULL,
    key_version         INTEGER NOT NULL DEFAULT 1,
    created_at          TEXT    NOT NULL,
    updated_at          TEXT    NOT NULL
);

-- 4. Execution jobs (detect / update / rollback / self_update) with step logs
CREATE TABLE IF NOT EXISTS jobs (
    id             TEXT    PRIMARY KEY,
    host_id        INTEGER NOT NULL REFERENCES hosts(id) ON DELETE CASCADE,
    host_name      TEXT    NOT NULL,
    container_name TEXT,
    kind           TEXT    NOT NULL CHECK (kind IN ('detect', 'update', 'rollback', 'self_update')),
    status         TEXT    NOT NULL DEFAULT 'pending'
                           CHECK (status IN ('pending', 'running', 'succeeded', 'rolled_back', 'failed')),
    from_digest    TEXT,
    to_digest      TEXT,
    summary        TEXT    NOT NULL DEFAULT '',
    steps_json     TEXT    NOT NULL DEFAULT '[]',
    started_at     TEXT    NOT NULL,
    finished_at    TEXT
);

CREATE INDEX IF NOT EXISTS idx_jobs_started_at
    ON jobs(started_at DESC);

CREATE INDEX IF NOT EXISTS idx_jobs_host_started
    ON jobs(host_id, started_at DESC);

CREATE INDEX IF NOT EXISTS idx_jobs_active_status
    ON jobs(status)
    WHERE status IN ('pending', 'running');

-- 5. Key-value global settings and single-owner auth state
CREATE TABLE IF NOT EXISTS settings (
    key        TEXT PRIMARY KEY,
    value      TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
