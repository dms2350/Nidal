# Nidal: plan de la v0.43 (encendido automático cuando el NAS arranca después)

> Fecha: 2026-12-23. Punto de partida: v0.42.11 (`ca03aee`).
> Objetivo: que tras un corte de luz, si el NAS tarda más que el host en arrancar, las VMs con los discos en él se enciendan solas en cuanto responda.

## Decisiones

- **D1. Solo se espera al almacén.** Al arrancar un host, si no se pudo montar el NFS de una VM con inicio automático (o con alta disponibilidad y que estaba encendida), no se intenta encender: queda esperando. Un fallo por otra causa (memoria, por ejemplo) no se reintenta, como hasta ahora.
- **D2. La espera se guarda en la base de datos** (`instances.waiting_store`, con `nodo/almacén`): sobrevive a un reinicio de Nidal. La VM consta como «deseada encendida». Sin plazo: espera lo que haga falta.
- **D3. Quien la enciende es el bucle que ya monta los almacenes** (cada 30 s), después de montar y en orden de arranque. Un NAS mudo no retrasa la reconciliación.
- **D4. La espera se anula** si el usuario apaga la VM, le quita el inicio automático, la mueve de nodo o de almacén o la convierte en plantilla. Encenderla de cualquier forma también la termina. Todo se vuelve a comprobar con la VM bloqueada, justo antes de encenderla.
- **D5. El historial tiene una entrada al empezar a esperar y otra al encenderse**, no una por intento.
- **D6. Alta disponibilidad:** si el nodo vuelve a caer mientras espera, la recuperación de siempre la lleva a otro, y la espera deja de valer porque el nodo ya no es el apuntado.

Fuera de la v0.43: un aviso propio en la ficha de la VM o por webhook, esperar a un NFS caído con el host ya en marcha (los discos siguen montados y QEMU se queda esperando).

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Control: migración 0043, espera y encendido | API con `FakeNode`; e2e multinodo con un NFS real que llega tarde |
| S2 | README, versión 0.43.0 | CI e ISO en verde |
