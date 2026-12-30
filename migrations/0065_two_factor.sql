-- Doble factor (docs/fase54-plan.md): un código de un solo uso además de la contraseña.
CREATE TABLE user_totp (
    user_id    TEXT    NOT NULL PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    -- En base32. Hace falta en claro para calcular los códigos.
    secret     TEXT    NOT NULL,
    created_at INTEGER NOT NULL,
    -- Último intervalo de 30 s usado: un código no vale dos veces.
    last_step  INTEGER NOT NULL,
    failures   INTEGER NOT NULL DEFAULT 0,
    -- Hasta cuándo no se admiten códigos, por demasiados fallos (segundos Unix).
    locked_until INTEGER NOT NULL DEFAULT 0
) STRICT;

-- Claves de recuperación sin usar; al usar una se borra.
CREATE TABLE recovery_codes (
    user_id   TEXT NOT NULL REFERENCES user_totp (user_id) ON DELETE CASCADE,
    code_hash TEXT NOT NULL,
    PRIMARY KEY (user_id, code_hash)
) STRICT;
