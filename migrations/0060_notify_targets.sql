-- Destinos de los avisos (docs/fase52-plan.md), además del webhook de `NIDAL_NOTIFY_WEBHOOK`.
CREATE TABLE notify_targets (
    id         TEXT    NOT NULL PRIMARY KEY,
    name       TEXT    NOT NULL UNIQUE,
    kind       TEXT    NOT NULL,
    -- JSON con la dirección y las claves; depende del tipo.
    config     TEXT    NOT NULL,
    comment    TEXT    NOT NULL DEFAULT '',
    enabled    INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    created_at INTEGER NOT NULL
) STRICT;
