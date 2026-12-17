-- Fase 2: CD-ROM por instancia y progreso/log de tareas. Solo ADD COLUMN: sin reconstruir tablas.
ALTER TABLE instances ADD COLUMN cdrom0_image_id TEXT REFERENCES images (id) ON DELETE SET NULL;
ALTER TABLE instances ADD COLUMN cdrom1_image_id TEXT REFERENCES images (id) ON DELETE SET NULL;
ALTER TABLE tasks ADD COLUMN progress   INTEGER;              -- 0..100; NULL si se desconoce
ALTER TABLE tasks ADD COLUMN log        TEXT NOT NULL DEFAULT '';
ALTER TABLE tasks ADD COLUMN started_at INTEGER;
CREATE INDEX tasks_by_created ON tasks (project_id, created_at);
