-- Nodos que gestiona este plano de control (v0.4). `local` es este mismo servidor y existe siempre.
CREATE TABLE nodes (
    id               TEXT    NOT NULL PRIMARY KEY,
    name             TEXT    NOT NULL UNIQUE,
    -- URL HTTPS del agente remoto; NULL en el nodo local.
    url              TEXT,
    -- Huella SHA-256 del certificado de cliente del nodo; NULL en el nodo local.
    cert_fingerprint TEXT,
    created_at       INTEGER NOT NULL
) STRICT;

INSERT INTO nodes (id, name, created_at) VALUES ('local', 'local', unixepoch());

-- Nodo donde vive cada VM.
ALTER TABLE instances ADD COLUMN node_id TEXT NOT NULL DEFAULT 'local';
