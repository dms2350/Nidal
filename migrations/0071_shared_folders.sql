-- Carpetas de un nodo que se pueden dar a sus VMs (docs/fase59-plan.md).
CREATE TABLE shared_folders (
    id      INTEGER PRIMARY KEY,
    node_id TEXT NOT NULL REFERENCES nodes (id) ON DELETE CASCADE,
    -- También la etiqueta con que la monta la VM.
    name    TEXT NOT NULL,
    path    TEXT NOT NULL,
    comment TEXT NOT NULL DEFAULT '',
    UNIQUE (node_id, name)
) STRICT;

CREATE TABLE instance_folders (
    instance_id TEXT    NOT NULL REFERENCES instances (id) ON DELETE CASCADE,
    folder_id   INTEGER NOT NULL REFERENCES shared_folders (id),
    read_only   INTEGER NOT NULL CHECK (read_only IN (0, 1)),
    PRIMARY KEY (instance_id, folder_id)
) STRICT;
