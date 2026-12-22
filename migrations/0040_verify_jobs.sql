-- Comprobar las copias de forma programada (v0.35, docs/fase35-plan.md): opción de cada tarea.
ALTER TABLE backup_jobs ADD COLUMN verify INTEGER NOT NULL DEFAULT 0 CHECK (verify IN (0, 1));
