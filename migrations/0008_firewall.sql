-- Cortafuegos de entrada de cada VM (JSON de nidal_common::Firewall).
ALTER TABLE instances ADD COLUMN firewall TEXT NOT NULL DEFAULT '{"enabled":false,"rules":[]}';
