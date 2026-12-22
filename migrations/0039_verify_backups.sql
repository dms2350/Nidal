-- Comprobar las copias (v0.34, docs/fase34-plan.md): cuándo se comprobó cada una y, si está dañada,
-- por qué.
ALTER TABLE backups ADD COLUMN verified_at INTEGER;
ALTER TABLE backups ADD COLUMN verify_error TEXT;
