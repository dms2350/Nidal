-- Almacén de los discos de la VM (v0.8): `local` (instances/ del nodo) o el nombre de un almacén
-- NFS de backup_stores, donde van en vms/<id>/ y los ven todos los nodos.
ALTER TABLE instances ADD COLUMN store TEXT NOT NULL DEFAULT 'local';
