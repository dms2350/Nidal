-- Protección contra borrado: con ella no se puede borrar la VM ni quitar sus discos de datos.
ALTER TABLE instances ADD COLUMN protection INTEGER NOT NULL DEFAULT 0 CHECK (protection IN (0, 1));
