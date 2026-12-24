-- La instantánea lleva también la memoria de la VM (docs/fase48-plan.md).
ALTER TABLE instance_snapshots ADD COLUMN ram INTEGER NOT NULL DEFAULT 0;
