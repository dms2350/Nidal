-- Reglas de afinidad (docs/fase53-plan.md): en qué nodos se enciende una VM al recuperarla, y con cuáles.
CREATE TABLE ha_rules (
    id         TEXT    NOT NULL PRIMARY KEY,
    name       TEXT    NOT NULL UNIQUE,
    kind       TEXT    NOT NULL,
    strict     INTEGER NOT NULL DEFAULT 0 CHECK (strict IN (0, 1)),
    enabled    INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    comment    TEXT    NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL
) STRICT;

CREATE TABLE ha_rule_vms (
    rule_id     TEXT NOT NULL REFERENCES ha_rules (id) ON DELETE CASCADE,
    instance_id TEXT NOT NULL REFERENCES instances (id) ON DELETE CASCADE,
    PRIMARY KEY (rule_id, instance_id)
) STRICT;

CREATE TABLE ha_rule_nodes (
    rule_id TEXT NOT NULL REFERENCES ha_rules (id) ON DELETE CASCADE,
    node_id TEXT NOT NULL REFERENCES nodes (id) ON DELETE CASCADE,
    PRIMARY KEY (rule_id, node_id)
) STRICT;
