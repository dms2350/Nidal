-- Redes VLAN sobre el puente de la red `lan` (v0.29, docs/fase29-plan.md): etiqueta 802.1Q, o NULL en
-- las redes `default` y `lan`. En ellas `bridge` es `<puente>.<etiqueta>`.
ALTER TABLE networks ADD COLUMN vlan INTEGER CHECK (vlan BETWEEN 1 AND 4094);
CREATE UNIQUE INDEX networks_vlan ON networks (project_id, vlan);
