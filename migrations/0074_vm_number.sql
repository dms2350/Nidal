-- Número corto de cada VM (docs/fase63-plan.md), único en el centro de datos. El id interno sigue siendo el UUID.
ALTER TABLE instances ADD COLUMN number INTEGER CHECK (number BETWEEN 100 AND 999999999);
UPDATE instances SET number = 99 + (SELECT count(*) FROM instances o WHERE (o.created_at, o.rowid) <= (instances.created_at, instances.rowid));
CREATE UNIQUE INDEX instances_number ON instances (number);
-- El más alto usado hasta ahora: el de una VM borrada no se vuelve a proponer.
ALTER TABLE projects ADD COLUMN last_number INTEGER NOT NULL DEFAULT 99;
UPDATE projects SET last_number = 99 + (SELECT count(*) FROM instances);
-- El de la VM al hacer la copia, que puede sobrevivirla.
ALTER TABLE backups ADD COLUMN instance_number INTEGER;
UPDATE backups SET instance_number = (SELECT number FROM instances WHERE id = instance_id);
