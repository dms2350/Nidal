-- Contenedores (docs/fase65-plan.md): lo que un contenedor tiene y una VM no, en JSON. Nula, es una VM.
ALTER TABLE instances ADD COLUMN container TEXT;
