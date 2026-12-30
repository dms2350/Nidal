-- Caducidad y comentario de los tokens de API (docs/fase54-plan.md).
-- Segundos Unix; NULL = no caduca.
ALTER TABLE api_tokens ADD COLUMN expires_at INTEGER;
ALTER TABLE api_tokens ADD COLUMN comment TEXT NOT NULL DEFAULT '';
