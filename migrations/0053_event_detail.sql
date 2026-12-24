-- Lo que tardó la acción, en milisegundos, y la tarea que la hizo, si fue una (docs/fase48-plan.md). NULL en las anteriores a la v0.48.5.
ALTER TABLE instance_events ADD COLUMN ms INTEGER;
ALTER TABLE instance_events ADD COLUMN task_id TEXT;
