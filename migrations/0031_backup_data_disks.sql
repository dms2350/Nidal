-- Copias de todos los discos (v0.18): JSON con los discos de datos que lleva la copia
-- ([{"slot": 1, "size_gb": 20}]); [] en las anteriores, que solo guardaban el del sistema.
ALTER TABLE backups ADD COLUMN data_disks TEXT NOT NULL DEFAULT '[]';
