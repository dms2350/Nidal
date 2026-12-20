-- no-transaction
-- Modelos de tarjeta e1000e y vmxnet3 (el de las VMs de VMware). SQLite no deja cambiar un CHECK
-- sin reconstruir la tabla, y a instances la referencian otras tablas: se reconstruye con las claves
-- ajenas apagadas (si no, el DROP borraría en cascada) y dentro de una transacción propia.
PRAGMA foreign_keys = OFF;
BEGIN;

CREATE TABLE instances_new (
    id             TEXT    NOT NULL PRIMARY KEY,
    project_id     TEXT    NOT NULL REFERENCES projects (id),
    name           TEXT    NOT NULL,
    vcpus          INTEGER NOT NULL,
    memory_mb      INTEGER NOT NULL,
    firmware       TEXT    NOT NULL CHECK (firmware IN ('bios', 'uefi')),
    image_id       TEXT    NOT NULL REFERENCES images (id),
    disk_gb        INTEGER NOT NULL,
    cloud_user     TEXT    NOT NULL,
    ssh_keys       TEXT    NOT NULL, -- array JSON
    desired_state  TEXT    NOT NULL CHECK (desired_state IN ('running', 'stopped')),
    observed_state TEXT    NOT NULL CHECK (observed_state IN ('running', 'stopped', 'paused', 'error')),
    created_at     INTEGER NOT NULL,
    cdrom0_image_id TEXT REFERENCES images (id) ON DELETE SET NULL,
    cdrom1_image_id TEXT REFERENCES images (id) ON DELETE SET NULL,
    notes          TEXT    NOT NULL DEFAULT '',
    tags           TEXT    NOT NULL DEFAULT '[]',
    autostart      INTEGER NOT NULL DEFAULT 0 CHECK (autostart IN (0, 1)),
    start_order    INTEGER NOT NULL DEFAULT 0,
    disk_bus       TEXT    NOT NULL DEFAULT 'virtio' CHECK (disk_bus IN ('virtio', 'sata')),
    nic_model      TEXT    NOT NULL DEFAULT 'virtio' CHECK (nic_model IN ('virtio', 'e1000', 'e1000e', 'vmxnet3')),
    firewall       TEXT    NOT NULL DEFAULT '{"enabled":false,"rules":[]}',
    UNIQUE (project_id, name)
) STRICT;
INSERT INTO instances_new (id, project_id, name, vcpus, memory_mb, firmware, image_id, disk_gb, cloud_user, ssh_keys,
        desired_state, observed_state, created_at, cdrom0_image_id, cdrom1_image_id, notes, tags, autostart,
        start_order, disk_bus, nic_model, firewall)
    SELECT id, project_id, name, vcpus, memory_mb, firmware, image_id, disk_gb, cloud_user, ssh_keys,
        desired_state, observed_state, created_at, cdrom0_image_id, cdrom1_image_id, notes, tags, autostart,
        start_order, disk_bus, nic_model, firewall FROM instances;
DROP TABLE instances;
ALTER TABLE instances_new RENAME TO instances;

CREATE TABLE nics_new (
    id          TEXT NOT NULL PRIMARY KEY,
    project_id  TEXT NOT NULL REFERENCES projects (id),
    instance_id TEXT NOT NULL REFERENCES instances (id) ON DELETE CASCADE,
    network_id  TEXT NOT NULL REFERENCES networks (id),
    mac         TEXT NOT NULL UNIQUE,
    ip          TEXT,
    prefix      INTEGER,
    gateway     TEXT,
    slot        INTEGER NOT NULL DEFAULT 0 CHECK (slot BETWEEN 0 AND 7),
    model       TEXT NOT NULL DEFAULT 'virtio' CHECK (model IN ('virtio', 'e1000', 'e1000e', 'vmxnet3')),
    UNIQUE (network_id, ip)
) STRICT;
INSERT INTO nics_new (id, project_id, instance_id, network_id, mac, ip, prefix, gateway, slot, model)
    SELECT id, project_id, instance_id, network_id, mac, ip, prefix, gateway, slot, model FROM nics;
DROP TABLE nics;
ALTER TABLE nics_new RENAME TO nics;
CREATE UNIQUE INDEX nics_instance_slot ON nics (instance_id, slot);

COMMIT;
PRAGMA foreign_keys = ON;
