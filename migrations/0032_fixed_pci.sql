-- Discos de datos anteriores a la v0.20: siguen en el bus raíz de la VM, donde estaban, y solo se
-- quitan con ella apagada. Los nuevos (0) van en un puerto PCIe propio, que admite hacerlo en caliente.
ALTER TABLE volumes ADD COLUMN fixed_pci INTEGER NOT NULL DEFAULT 0;
UPDATE volumes SET fixed_pci = 1 WHERE slot > 0;
