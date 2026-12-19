-- v0.2.8: notas, etiquetas, inicio al arrancar el host (con orden) e historial de acciones por VM.
ALTER TABLE instances ADD COLUMN notes TEXT NOT NULL DEFAULT '';
-- Lista JSON de etiquetas.
ALTER TABLE instances ADD COLUMN tags TEXT NOT NULL DEFAULT '[]';
ALTER TABLE instances ADD COLUMN autostart INTEGER NOT NULL DEFAULT 0 CHECK (autostart IN (0, 1));
-- Menor arranca antes; empate por fecha de creación.
ALTER TABLE instances ADD COLUMN start_order INTEGER NOT NULL DEFAULT 0;
-- Hasta ahora volvían a encenderse tras reiniciar el host las VMs que estaban encendidas: se conserva.
UPDATE instances SET autostart = 1 WHERE desired_state = 'running';

CREATE TABLE instance_events (
    id          INTEGER NOT NULL PRIMARY KEY,
    project_id  TEXT    NOT NULL REFERENCES projects (id),
    instance_id TEXT    NOT NULL REFERENCES instances (id) ON DELETE CASCADE,
    at          INTEGER NOT NULL,
    action      TEXT    NOT NULL,
    -- NULL: lo hizo Nidal solo (autoarranque, apagado desde el invitado).
    user_id     TEXT    REFERENCES users (id) ON DELETE SET NULL,
    -- NULL si salió bien.
    error       TEXT
) STRICT;
CREATE INDEX instance_events_by_instance ON instance_events (instance_id, id);
