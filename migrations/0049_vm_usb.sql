-- Dispositivos USB del nodo que usa la VM: lista JSON de `fabricante:producto` o `bus-puerto` (docs/fase47-plan.md).
ALTER TABLE instances ADD COLUMN usb TEXT NOT NULL DEFAULT '[]';
