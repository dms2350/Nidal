-- Historial de uso de cada nodo (docs/fase49-plan.md), como `vm_metrics`.
CREATE TABLE node_metrics (
    node_id    TEXT NOT NULL REFERENCES nodes (id) ON DELETE CASCADE,
    step       INTEGER NOT NULL,
    ts         INTEGER NOT NULL,
    cpu        REAL NOT NULL,
    io         REAL NOT NULL,
    load       REAL NOT NULL,
    mem        REAL NOT NULL,
    swap       REAL NOT NULL,
    disk       REAL NOT NULL,
    net_rx     REAL NOT NULL,
    net_tx     REAL NOT NULL,
    cpu_max    REAL NOT NULL,
    io_max     REAL NOT NULL,
    load_max   REAL NOT NULL,
    mem_max    REAL NOT NULL,
    swap_max   REAL NOT NULL,
    disk_max   REAL NOT NULL,
    net_rx_max REAL NOT NULL,
    net_tx_max REAL NOT NULL,
    PRIMARY KEY (node_id, step, ts)
) STRICT, WITHOUT ROWID;
