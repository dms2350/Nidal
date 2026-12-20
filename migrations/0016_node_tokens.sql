-- Tokens de un solo uso para unir un nodo (v0.4). Solo se guarda el SHA-256 del token.
CREATE TABLE node_tokens (
    token_hash TEXT    NOT NULL PRIMARY KEY,
    expires_at INTEGER NOT NULL
) STRICT;
