-- Tareas programadas de copias de seguridad.
CREATE TABLE backup_jobs (
    id          TEXT    NOT NULL PRIMARY KEY,
    project_id  TEXT    NOT NULL REFERENCES projects (id),
    name        TEXT    NOT NULL,
    -- Bit n = día n de la semana (0 = domingo).
    days        INTEGER NOT NULL CHECK (days BETWEEN 1 AND 127),
    -- HH:MM, hora local del servidor.
    time        TEXT    NOT NULL,
    -- JSON: ids de las VMs; [] = todas.
    instances   TEXT    NOT NULL DEFAULT '[]',
    keep_last   INTEGER NOT NULL CHECK (keep_last BETWEEN 1 AND 365),
    enabled     INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    last_run_at INTEGER,
    created_at  INTEGER NOT NULL,
    UNIQUE (project_id, name)
) STRICT;

-- Copias hechas. El fichero (backups/<file>) guarda el disco; `config`, lo necesario para
-- restaurar (JSON con vcpus, memory_mb, disk_gb...). Sobreviven al borrado de la VM.
CREATE TABLE backups (
    id            TEXT    NOT NULL PRIMARY KEY,
    project_id    TEXT    NOT NULL REFERENCES projects (id),
    instance_id   TEXT    REFERENCES instances (id) ON DELETE SET NULL,
    instance_name TEXT    NOT NULL,
    job_id        TEXT    REFERENCES backup_jobs (id) ON DELETE SET NULL,
    created_at    INTEGER NOT NULL,
    size_bytes    INTEGER NOT NULL,
    file          TEXT    NOT NULL UNIQUE,
    vcpus         INTEGER NOT NULL,
    memory_mb     INTEGER NOT NULL,
    disk_gb       INTEGER NOT NULL
) STRICT;
CREATE INDEX backups_by_instance ON backups (instance_id, created_at);
