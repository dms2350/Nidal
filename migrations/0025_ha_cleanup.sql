-- VMs HA recuperadas en otro nodo (v0.9): cuando el nodo caído vuelve a responder, el control le
-- pide que la suelte (unidad, tap y enlace; los discos siguen en el almacén) y borra la fila.
CREATE TABLE ha_cleanup (
    instance_id TEXT NOT NULL,
    node_id     TEXT NOT NULL,
    PRIMARY KEY (instance_id, node_id)
) STRICT;
