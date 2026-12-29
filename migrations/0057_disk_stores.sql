-- Almacén de copias en un disco de un nodo (docs/fase50-plan.md): el nodo que lo tiene y el UUID de su
-- sistema de ficheros. NULL en los demás; en este, `server` y `export` van vacíos.
ALTER TABLE backup_stores ADD COLUMN node_id TEXT;
ALTER TABLE backup_stores ADD COLUMN disk TEXT;
