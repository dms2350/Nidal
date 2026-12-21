-- Modelo de CPU por VM (v0.10): `host` pasa la CPU del nodo tal cual (lo más rápido); un modelo
-- genérico permite migrar en vivo entre nodos con CPUs distintas.
ALTER TABLE instances ADD COLUMN cpu TEXT NOT NULL DEFAULT 'host';
