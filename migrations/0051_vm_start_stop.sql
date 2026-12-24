-- Segundos que se espera, al arrancar el nodo, entre encender la VM y la siguiente, y segundos que tiene el invitado para apagarse (docs/fase48-plan.md).
ALTER TABLE instances ADD COLUMN start_delay INTEGER NOT NULL DEFAULT 0;
ALTER TABLE instances ADD COLUMN shutdown_timeout INTEGER NOT NULL DEFAULT 30;
