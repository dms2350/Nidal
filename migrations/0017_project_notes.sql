-- Notas libres del centro de datos (página Notas de la web), una por proyecto.
ALTER TABLE projects ADD COLUMN notes TEXT NOT NULL DEFAULT '';
