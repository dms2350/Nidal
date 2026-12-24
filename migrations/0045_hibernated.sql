-- VM apagada con su RAM guardada (docs/fase46-plan.md). `observed_state` tiene un CHECK que no admite
-- otro valor sin rehacer la tabla: `state` junta los dos, y es lo que hay que leer.
ALTER TABLE instances ADD COLUMN hibernated INTEGER NOT NULL DEFAULT 0;
ALTER TABLE instances ADD COLUMN state TEXT GENERATED ALWAYS AS
    (CASE WHEN hibernated THEN 'hibernated' ELSE observed_state END) VIRTUAL;
