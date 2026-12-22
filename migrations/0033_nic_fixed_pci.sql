-- Tarjetas extra anteriores a la v0.21: siguen en el bus raíz de la VM, donde estaban (moverlas
-- cambiaría su nombre en el invitado), y solo se quitan con ella apagada. Las nuevas (0) van en un
-- puerto PCIe propio, que admite hacerlo en caliente.
ALTER TABLE nics ADD COLUMN fixed_pci INTEGER NOT NULL DEFAULT 0;
UPDATE nics SET fixed_pci = 1 WHERE slot > 0;
