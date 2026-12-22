-- Copias incrementales (v0.33, docs/fase33-plan.md): la tarea guarda solo lo que cambió desde su
-- copia anterior, y cada copia incremental apunta a la copia de la que parte.
ALTER TABLE backup_jobs ADD COLUMN incremental INTEGER NOT NULL DEFAULT 0 CHECK (incremental IN (0, 1));
ALTER TABLE backups ADD COLUMN base_id TEXT REFERENCES backups (id);
CREATE INDEX backups_by_base ON backups (base_id);
