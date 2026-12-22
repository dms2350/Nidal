# Nidal: plan de la v0.35 (comprobar las copias de forma programada)

> Fecha: 2026-12-22. Punto de partida: v0.34.0 (`485bbe0`).
> Objetivo: enterarse de que una copia se ha dañado sin tener que acordarse de comprobarla. Es lo que la D7 de la v0.34 dejó para después.

## Decisiones

- **D1. Opción de cada tarea programada (`verify`), apagada por defecto.** Lee las copias enteras: en un NFS lento cuesta tiempo y red, así que se elige.
- **D2. Al acabar todas las copias de la tarea, no después de cada una**, para no retrasar la copia de las demás VMs.
- **D3. Se comprueban las copias de la tarea sin comprobar y las comprobadas hace 6 días o más.** Las nuevas, enseguida; las viejas, más o menos cada semana, porque un disco puede estropearlas después. Son 6 y no 7 para que una tarea semanal, que nunca empieza a la misma hora exacta, no se salte una semana.
- **D4. Cada copia se lee una vez, de la más antigua a la más nueva**, y no la cadena entera por cada incremental. Las que parten de una dañada ya quedan marcadas y no se leen.
- **D5. Si alguna está dañada o no se pudo comprobar, la tarea falla**, y con eso sale el aviso de `NIDAL_NOTIFY_WEBHOOK`. La copia de esa noche ya está hecha.
- **D6. Las copias hechas a mano se siguen comprobando a mano.** Sin orden nueva entre nodos: sirve la de la v0.34.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Control: migración 0040, comprobación al final de la tarea | API |
| S2 | Web: casilla en la tarea y marca en la lista | check, vitest |
| S3 | Cierre: e2e, README, sitio, openapi, versión 0.35.0 | CI e ISO en verde |
