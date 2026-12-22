# Nidal: plan de la v0.17 (congelar los sistemas de ficheros del invitado)

> Fecha: 2026-12-21. Punto de partida: v0.16.0 (`908c7a2`).
> Objetivo: que las copias, instantáneas y clones de una VM encendida guarden un disco coherente, no el de un corte de luz.

## Decisiones

- **D1. Sin opción nueva.** Si el invitado tiene el QEMU Guest Agent, se congela siempre; si no responde en 2 s, todo sigue como hasta ahora. Ningún fallo al congelar impide la copia.
- **D2. Congelado lo mínimo.** `guest-fsfreeze-freeze` justo antes de la orden de QEMU que fija el instante (la `transaction` de `blockdev-backup` o `blockdev-snapshot-internal-sync`) y `guest-fsfreeze-thaw` en cuanto vuelve. La copia de los datos va después, con la VM escribiendo con normalidad.
- **D3. Nunca dejar una VM congelada.** Se descongela también si la orden falla, si congelar pasa de 30 s o si se cancela la petición, y se reintenta hasta que el invitado lo confirma. Una marca `frozen` en el directorio de ejecución de la VM hace que el agente la descongele al arrancar si se reinició a medias, e impide que dos operaciones se pisen.
- **D4. Se dice qué pasó.** El registro de la tarea de copia o clonado indica si se congeló o si el disco queda como tras un corte de luz.

Límites conocidos: congelar vacía a disco lo que el sistema del invitado tiene pendiente, no lo que una base de datos guarda en su propia memoria; para eso están los scripts de `fsfreeze-hook` del Guest Agent, dentro del invitado. Sin Guest Agent, cada operación en caliente espera 2 s más.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | `qga::with_frozen_fs` y su uso en copias, instantáneas y clones | Agente simulado (orden, error, cancelación, reinicio) y Debian real con `qemu-guest-agent` |
| S2 | Textos de la web y paso en el e2e multinodo | CI |
| S3 | Cierre: README, sitio, openapi, versión 0.17.0 | CI e ISO en verde |
