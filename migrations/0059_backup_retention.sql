-- Retención por periodos (docs/fase51-plan.md): además de las `keep_last` últimas copias, la más
-- reciente de cada día, semana y mes, tantos como se diga.
ALTER TABLE backup_jobs ADD COLUMN keep_daily INTEGER NOT NULL DEFAULT 0 CHECK (keep_daily BETWEEN 0 AND 365);
ALTER TABLE backup_jobs ADD COLUMN keep_weekly INTEGER NOT NULL DEFAULT 0 CHECK (keep_weekly BETWEEN 0 AND 365);
ALTER TABLE backup_jobs ADD COLUMN keep_monthly INTEGER NOT NULL DEFAULT 0 CHECK (keep_monthly BETWEEN 0 AND 365);
