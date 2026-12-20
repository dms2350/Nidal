-- Instantáneas internas del qcow2 de cada VM (el disco guarda los datos; aquí, lo que se muestra).
CREATE TABLE instance_snapshots (
    id          INTEGER NOT NULL PRIMARY KEY,
    project_id  TEXT    NOT NULL REFERENCES projects (id),
    instance_id TEXT    NOT NULL REFERENCES instances (id) ON DELETE CASCADE,
    name        TEXT    NOT NULL,
    description TEXT    NOT NULL DEFAULT '',
    created_at  INTEGER NOT NULL,
    vm_running  INTEGER NOT NULL CHECK (vm_running IN (0, 1)),
    UNIQUE (instance_id, name)
) STRICT;

-- Para discos importados (VMware) sin drivers virtio.
ALTER TABLE instances ADD COLUMN disk_bus TEXT NOT NULL DEFAULT 'virtio' CHECK (disk_bus IN ('virtio', 'sata'));
ALTER TABLE instances ADD COLUMN nic_model TEXT NOT NULL DEFAULT 'virtio' CHECK (nic_model IN ('virtio', 'e1000'));
