-- Varias tarjetas por VM: la 0 es la principal (modelo en instances.nic_model); de la 1 a la 7,
-- las adicionales, cada una con su modelo.
ALTER TABLE nics ADD COLUMN slot INTEGER NOT NULL DEFAULT 0 CHECK (slot BETWEEN 0 AND 7);
ALTER TABLE nics ADD COLUMN model TEXT NOT NULL DEFAULT 'virtio' CHECK (model IN ('virtio', 'e1000'));
CREATE UNIQUE INDEX nics_instance_slot ON nics (instance_id, slot);
