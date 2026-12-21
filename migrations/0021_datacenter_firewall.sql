-- Cortafuegos del centro de datos (JSON de nidal_common::Firewall): sus reglas van antes de las
-- de cada VM que tiene el cortafuegos activo.
ALTER TABLE projects ADD COLUMN firewall TEXT NOT NULL DEFAULT '{"enabled":false,"rules":[]}';
