-- Opciones generales (JSON de api::options::Options; docs/fase55-plan.md).
ALTER TABLE projects ADD COLUMN options TEXT NOT NULL DEFAULT '{}';
