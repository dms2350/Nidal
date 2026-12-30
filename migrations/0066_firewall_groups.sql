-- Grupos de reglas y listas de direcciones del cortafuegos (docs/fase55-plan.md). Se citan por su nombre en el JSON de
-- los cortafuegos, y el control los despliega: el agente solo ve reglas sueltas.
CREATE TABLE firewall_groups (
    project_id TEXT NOT NULL REFERENCES projects (id),
    name       TEXT NOT NULL,
    comment    TEXT NOT NULL DEFAULT '',
    -- Lista JSON de nidal_common::FirewallRule.
    rules      TEXT NOT NULL,
    PRIMARY KEY (project_id, name)
) STRICT;

CREATE TABLE firewall_lists (
    project_id TEXT NOT NULL REFERENCES projects (id),
    name       TEXT NOT NULL,
    comment    TEXT NOT NULL DEFAULT '',
    -- Lista JSON de direcciones o redes IPv4.
    addresses  TEXT NOT NULL,
    PRIMARY KEY (project_id, name)
) STRICT;
