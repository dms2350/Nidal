-- Almacenes de copias en S3 (docs/fase42-plan.md): JSON de nidal_common::S3Store, con sus claves.
-- NULL si es NFS; si no, `server` y `export` van vacíos.
ALTER TABLE backup_stores ADD COLUMN s3 TEXT;
