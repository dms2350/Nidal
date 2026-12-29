-- Un almacén desactivado no se monta en ningún nodo (docs/fase50-plan.md).
ALTER TABLE backup_stores ADD COLUMN enabled INTEGER NOT NULL DEFAULT 1;
