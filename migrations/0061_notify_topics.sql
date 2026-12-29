-- Qué avisos recibe cada destino (docs/fase52-plan.md): JSON con los temas; NULL = todos.
ALTER TABLE notify_targets ADD COLUMN topics TEXT;
