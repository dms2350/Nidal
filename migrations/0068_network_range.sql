-- Comentario de cada red y, en las internas, qué IPs reparte Nidal (docs/fase56-plan.md). NULL = toda la subred.
ALTER TABLE networks ADD COLUMN comment TEXT NOT NULL DEFAULT '';
ALTER TABLE networks ADD COLUMN range_start TEXT;
ALTER TABLE networks ADD COLUMN range_end TEXT;
