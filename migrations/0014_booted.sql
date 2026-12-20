-- CPU y RAM con que arrancó la VM: si difieren de vcpus/memory_mb, hay cambios pendientes de reinicio.
ALTER TABLE instances ADD COLUMN booted_vcpus INTEGER;
ALTER TABLE instances ADD COLUMN booted_memory_mb INTEGER;
