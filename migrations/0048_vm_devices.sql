-- Tarjeta gráfica, límite de CPU (% de un núcleo) y devolución de la RAM libre (docs/fase47-plan.md).
ALTER TABLE instances ADD COLUMN display TEXT NOT NULL DEFAULT 'std';
ALTER TABLE instances ADD COLUMN cpu_limit INTEGER;
ALTER TABLE instances ADD COLUMN balloon INTEGER NOT NULL DEFAULT 0;
