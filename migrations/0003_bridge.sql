-- v0.2.5: redes en modo puente. En una red 'bridge' la IP de la VM la da el DHCP de la red física,
-- así que Nidal no la asigna: networks.cidr/gateway quedan vacíos y nics.ip a NULL.
ALTER TABLE networks ADD COLUMN kind TEXT NOT NULL DEFAULT 'nat' CHECK (kind IN ('nat', 'bridge'));

-- nics.ip pasa a admitir NULL: SQLite no permite quitar un NOT NULL sin reconstruir la tabla.
-- Ninguna tabla referencia a nics, así que se puede borrar y renombrar sin tocar claves ajenas.
CREATE TABLE nics_new (
    id          TEXT NOT NULL PRIMARY KEY,
    project_id  TEXT NOT NULL REFERENCES projects (id),
    instance_id TEXT NOT NULL REFERENCES instances (id) ON DELETE CASCADE,
    network_id  TEXT NOT NULL REFERENCES networks (id),
    mac         TEXT NOT NULL UNIQUE,
    ip          TEXT,
    UNIQUE (network_id, ip)
) STRICT;
INSERT INTO nics_new (id, project_id, instance_id, network_id, mac, ip)
    SELECT id, project_id, instance_id, network_id, mac, ip FROM nics;
DROP TABLE nics;
ALTER TABLE nics_new RENAME TO nics;
