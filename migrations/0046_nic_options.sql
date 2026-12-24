-- Opciones de cada tarjeta de red (docs/fase47-plan.md): cable desconectado y límite de velocidad.
ALTER TABLE nics ADD COLUMN link_down INTEGER NOT NULL DEFAULT 0;
ALTER TABLE nics ADD COLUMN rate_mbit INTEGER;
