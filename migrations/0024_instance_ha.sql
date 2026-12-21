-- Alta disponibilidad (v0.9): si el nodo de la VM cae, el control la enciende en otro nodo.
-- Solo con discos en un almacén compartido (store distinto de `local`).
ALTER TABLE instances ADD COLUMN ha INTEGER NOT NULL DEFAULT 0 CHECK (ha IN (0, 1));
