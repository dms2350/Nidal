-- Lo de cada nodo que guarda el control (docs/fase63-plan.md).
ALTER TABLE nodes ADD COLUMN notes TEXT NOT NULL DEFAULT '';
-- Segundos que espera al arrancar antes de encender la primera VM.
ALTER TABLE nodes ADD COLUMN start_delay INTEGER NOT NULL DEFAULT 0 CHECK (start_delay BETWEEN 0 AND 300);
-- Dirección MAC para encenderlo por la red desde otro nodo; vacía, sin elegir.
ALTER TABLE nodes ADD COLUMN wol_mac TEXT NOT NULL DEFAULT '';
