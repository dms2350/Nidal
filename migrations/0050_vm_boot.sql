-- Reloj de la VM en hora local y orden de arranque: lista JSON de `diskN`, `cdN` y `netN`; vacía, el disco del sistema y el CD 0 (docs/fase48-plan.md).
ALTER TABLE instances ADD COLUMN rtc_local INTEGER NOT NULL DEFAULT 0;
ALTER TABLE instances ADD COLUMN boot_order TEXT NOT NULL DEFAULT '[]';
