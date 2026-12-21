-- Cuota del proyecto (JSON de api::quota::Quota: vcpus, memory_mb, disk_gb; sin valor = sin límite).
ALTER TABLE projects ADD COLUMN quota TEXT NOT NULL DEFAULT '{}';
