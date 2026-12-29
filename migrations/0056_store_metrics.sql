-- Historial de uso de cada almacén (docs/fase50-plan.md), como `node_metrics`. `store_id` es su nombre,
-- con `nodo/` delante si es de un solo nodo. `total` es 0 si no se sabe (un S3).
CREATE TABLE store_metrics (
    store_id  TEXT NOT NULL,
    step      INTEGER NOT NULL,
    ts        INTEGER NOT NULL,
    used      REAL NOT NULL,
    total     REAL NOT NULL,
    used_max  REAL NOT NULL,
    total_max REAL NOT NULL,
    PRIMARY KEY (store_id, step, ts)
) STRICT, WITHOUT ROWID;
