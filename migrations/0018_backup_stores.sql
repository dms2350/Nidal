-- Almacenes de copias de seguridad en NFS (v0.5). Son del clúster: cada nodo los monta en
-- /var/lib/nidal/backup-stores/<name>. El almacén `local` (la carpeta backups/ de cada nodo)
-- no tiene fila: existe siempre.
CREATE TABLE backup_stores (
    name       TEXT    NOT NULL PRIMARY KEY CHECK (name <> 'local'),
    server     TEXT    NOT NULL,
    export     TEXT    NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;

ALTER TABLE backups ADD COLUMN store TEXT NOT NULL DEFAULT 'local';
