-- Configuración de la VM al hacer la copia (v0.27, docs/fase27-plan.md), en JSON: lo que hace falta
-- para restaurarla como VM nueva aunque la original ya no exista. NULL en las copias anteriores.
ALTER TABLE backups ADD COLUMN config TEXT;
