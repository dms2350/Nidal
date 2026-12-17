-- Esquema inicial de Nidal (Fase 1).
-- IDs: UUID con guiones en TEXT. Fechas: segundos Unix en INTEGER.
-- Toda tabla de recursos lleva project_id; projects, users y sessions son identidad.

CREATE TABLE projects (
    id         TEXT    NOT NULL PRIMARY KEY,
    name       TEXT    NOT NULL UNIQUE,
    created_at INTEGER NOT NULL
) STRICT;

-- Mismo UUID que nidal_common::DEFAULT_PROJECT_ID.
INSERT INTO projects (id, name, created_at)
VALUES ('00000000-0000-0000-0000-000000000001', 'default', unixepoch());

CREATE TABLE users (
    id            TEXT    NOT NULL PRIMARY KEY,
    username      TEXT    NOT NULL UNIQUE,
    password_hash TEXT    NOT NULL,
    created_at    INTEGER NOT NULL
) STRICT;

CREATE TABLE sessions (
    token_hash TEXT    NOT NULL PRIMARY KEY,
    user_id    TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    expires_at INTEGER NOT NULL
) STRICT;

CREATE TABLE api_tokens (
    id           TEXT    NOT NULL PRIMARY KEY,
    project_id   TEXT    NOT NULL REFERENCES projects (id),
    user_id      TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name         TEXT    NOT NULL,
    token_hash   TEXT    NOT NULL UNIQUE,
    created_at   INTEGER NOT NULL,
    last_used_at INTEGER,
    revoked_at   INTEGER
) STRICT;

CREATE TABLE images (
    id         TEXT    NOT NULL PRIMARY KEY,
    project_id TEXT    NOT NULL REFERENCES projects (id),
    name       TEXT    NOT NULL,
    format     TEXT    NOT NULL,
    path       TEXT    NOT NULL,
    size_bytes INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    UNIQUE (project_id, name)
) STRICT;

CREATE TABLE networks (
    id         TEXT NOT NULL PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects (id),
    name       TEXT NOT NULL,
    bridge     TEXT NOT NULL,
    cidr       TEXT NOT NULL,
    gateway    TEXT NOT NULL,
    UNIQUE (project_id, name)
) STRICT;

INSERT INTO networks (id, project_id, name, bridge, cidr, gateway)
VALUES ('00000000-0000-0000-0000-000000000002', '00000000-0000-0000-0000-000000000001',
        'default', 'nidalbr0', '10.77.0.0/24', '10.77.0.1');

CREATE TABLE instances (
    id             TEXT    NOT NULL PRIMARY KEY,
    project_id     TEXT    NOT NULL REFERENCES projects (id),
    name           TEXT    NOT NULL,
    vcpus          INTEGER NOT NULL,
    memory_mb      INTEGER NOT NULL,
    firmware       TEXT    NOT NULL CHECK (firmware IN ('bios', 'uefi')),
    image_id       TEXT    NOT NULL REFERENCES images (id),
    disk_gb        INTEGER NOT NULL,
    cloud_user     TEXT    NOT NULL,
    ssh_keys       TEXT    NOT NULL, -- array JSON
    desired_state  TEXT    NOT NULL CHECK (desired_state IN ('running', 'stopped')),
    observed_state TEXT    NOT NULL CHECK (observed_state IN ('running', 'stopped', 'paused', 'error')),
    created_at     INTEGER NOT NULL,
    UNIQUE (project_id, name)
) STRICT;

CREATE TABLE volumes (
    id               TEXT    NOT NULL PRIMARY KEY,
    project_id       TEXT    NOT NULL REFERENCES projects (id),
    instance_id      TEXT    REFERENCES instances (id) ON DELETE CASCADE,
    path             TEXT    NOT NULL,
    size_bytes       INTEGER NOT NULL,
    backing_image_id TEXT    REFERENCES images (id)
) STRICT;

CREATE TABLE nics (
    id          TEXT NOT NULL PRIMARY KEY,
    project_id  TEXT NOT NULL REFERENCES projects (id),
    instance_id TEXT NOT NULL REFERENCES instances (id) ON DELETE CASCADE,
    network_id  TEXT NOT NULL REFERENCES networks (id),
    mac         TEXT NOT NULL UNIQUE,
    ip          TEXT NOT NULL,
    UNIQUE (network_id, ip)
) STRICT;

-- Sin uso en la Fase 1.
CREATE TABLE tasks (
    id          TEXT    NOT NULL PRIMARY KEY,
    project_id  TEXT    NOT NULL REFERENCES projects (id),
    kind        TEXT    NOT NULL,
    target_id   TEXT,
    status      TEXT    NOT NULL CHECK (status IN ('queued', 'running', 'succeeded', 'failed')),
    error       TEXT,
    user_id     TEXT    REFERENCES users (id),
    created_at  INTEGER NOT NULL,
    finished_at INTEGER
) STRICT;
