-- Opciones de cada disco (docs/fase47-plan.md): JSON de `DiskOptions`; lo que falte, por defecto.
ALTER TABLE volumes ADD COLUMN options TEXT NOT NULL DEFAULT '{}';
