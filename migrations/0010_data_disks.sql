-- Discos de datos: el 0 es el del sistema; del 1 al 3, discos vacíos independientes.
ALTER TABLE volumes ADD COLUMN slot INTEGER NOT NULL DEFAULT 0 CHECK (slot BETWEEN 0 AND 3);
CREATE UNIQUE INDEX volumes_instance_slot ON volumes (instance_id, slot);
