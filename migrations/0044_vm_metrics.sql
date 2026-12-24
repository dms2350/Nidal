-- Historial de uso de cada VM (docs/fase46-plan.md): un punto por VM, tamaño de tramo (`step`, en segundos)
-- e inicio del tramo (`ts`, segundos Unix), con la media y el máximo de cada medida.
CREATE TABLE vm_metrics (
    instance_id TEXT NOT NULL REFERENCES instances (id) ON DELETE CASCADE,
    step        INTEGER NOT NULL,
    ts          INTEGER NOT NULL,
    cpu         REAL NOT NULL,
    mem         REAL NOT NULL,
    disk_rd     REAL NOT NULL,
    disk_wr     REAL NOT NULL,
    net_rx      REAL NOT NULL,
    net_tx      REAL NOT NULL,
    cpu_max     REAL NOT NULL,
    mem_max     REAL NOT NULL,
    disk_rd_max REAL NOT NULL,
    disk_wr_max REAL NOT NULL,
    net_rx_max  REAL NOT NULL,
    net_tx_max  REAL NOT NULL,
    PRIMARY KEY (instance_id, step, ts)
) STRICT, WITHOUT ROWID;
