-- Plantillas de VM (v0.12): una plantilla no se enciende; sirve de origen para clonar VMs.
ALTER TABLE instances ADD COLUMN template INTEGER NOT NULL DEFAULT 0;
