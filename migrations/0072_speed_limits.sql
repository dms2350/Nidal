-- Límite de velocidad de cada tarea, en MiB/s (docs/fase60-plan.md). NULL: el del centro de datos; 0: sin límite.
ALTER TABLE backup_jobs ADD COLUMN limit_mib INTEGER CHECK (limit_mib BETWEEN 0 AND 100000);
ALTER TABLE replicas ADD COLUMN limit_mib INTEGER CHECK (limit_mib BETWEEN 0 AND 100000);
-- Proxy de salida, en JSON y con su contraseña; NULL: ninguno.
ALTER TABLE projects ADD COLUMN proxy TEXT;
