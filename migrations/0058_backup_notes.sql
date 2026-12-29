-- Notas y protección de cada copia (docs/fase51-plan.md): una protegida no se borra, ni a mano ni al
-- sobrar en su tarea.
ALTER TABLE backups ADD COLUMN notes TEXT NOT NULL DEFAULT '';
ALTER TABLE backups ADD COLUMN protected INTEGER NOT NULL DEFAULT 0 CHECK (protected IN (0, 1));
-- Una tarea nacía con la fecha de su creación como última ejecución: ahora, sin ninguna.
UPDATE backup_jobs SET last_run_at = NULL WHERE last_run_at = created_at;
