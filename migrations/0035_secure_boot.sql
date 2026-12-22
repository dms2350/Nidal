-- Secure Boot (docs/fase25-plan.md). Sus variables UEFI viven en la carpeta de la VM, no aquí.
ALTER TABLE instances ADD COLUMN secure_boot INTEGER NOT NULL DEFAULT 0;
