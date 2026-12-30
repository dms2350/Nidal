-- Réplica de los discos de una VM en otro nodo (docs/fase58-plan.md).
-- Sin clave ajena a la VM: si se borra, la fila queda hasta que el nodo de destino borra la copia.
CREATE TABLE replicas (
    instance_id TEXT    NOT NULL,
    node_id     TEXT    NOT NULL REFERENCES nodes (id) ON DELETE CASCADE,
    every_min   INTEGER NOT NULL CHECK (every_min BETWEEN 5 AND 10080),
    enabled     INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    -- Quitada: falta que el nodo borre la copia.
    removed     INTEGER NOT NULL DEFAULT 0 CHECK (removed IN (0, 1)),
    comment     TEXT    NOT NULL DEFAULT '',
    created_at  INTEGER NOT NULL,
    last_try_at INTEGER,
    -- De cuándo son los discos que tiene el destino.
    last_ok_at  INTEGER,
    took_ms     INTEGER,
    bytes       INTEGER,
    error       TEXT,
    PRIMARY KEY (instance_id, node_id)
) STRICT;
