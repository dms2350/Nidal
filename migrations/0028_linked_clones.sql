-- Clones enlazados (v0.13): la plantilla en cuyos discos se apoyan los de esta VM; NULL = discos
-- propios. La referencia impide borrar la fila de una plantilla con clones.
ALTER TABLE instances ADD COLUMN linked_to TEXT REFERENCES instances(id);
