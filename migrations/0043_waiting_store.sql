-- VM que espera a su NFS para encenderse sola tras arrancar el host: `nodo/almacén` (docs/fase43-plan.md).
ALTER TABLE instances ADD COLUMN waiting_store TEXT;
