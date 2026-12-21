-- Nodo que hizo cada copia (v0.5.1): las del almacén `local` solo están en ese nodo.
ALTER TABLE backups ADD COLUMN node_id TEXT NOT NULL DEFAULT 'local';
