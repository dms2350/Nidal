-- Servidores externos a los que se mandan las métricas (docs/fase57-plan.md).
CREATE TABLE metric_servers (
    id         TEXT    NOT NULL PRIMARY KEY,
    name       TEXT    NOT NULL UNIQUE,
    kind       TEXT    NOT NULL CHECK (kind IN ('influxdb', 'graphite')),
    -- InfluxDB: URL. Graphite: `servidor:puerto`.
    address    TEXT    NOT NULL,
    org        TEXT    NOT NULL DEFAULT '',
    bucket     TEXT    NOT NULL DEFAULT '',
    token      TEXT    NOT NULL DEFAULT '',
    -- Principio de cada ruta de Graphite.
    prefix     TEXT    NOT NULL DEFAULT '',
    enabled    INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    created_at INTEGER NOT NULL
) STRICT;
