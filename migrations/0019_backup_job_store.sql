-- Almacén de destino de cada tarea programada de copias (v0.5).
ALTER TABLE backup_jobs ADD COLUMN store TEXT NOT NULL DEFAULT 'local';
