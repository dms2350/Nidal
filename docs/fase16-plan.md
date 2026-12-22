# Nidal: plan de la v0.16 (clonar una VM encendida)

> Fecha: 2026-12-21. Punto de partida: v0.15.0 (`d58af95`).
> Objetivo: sacar una copia de una VM en servicio sin apagarla. Hasta ahora clonar exigía la VM parada.

## Decisiones

- **D1. Misma API.** `POST /api/instances/{id}/clone` deja de exigir la origen parada; sin opción nueva. El agente mira si la VM está en marcha y elige el mecanismo. Solo da 409 con la VM en error.
- **D2. Discos.** Encendida, QEMU copia con `blockdev-backup` (como las copias de seguridad), un trabajo por disco lanzados en una `transaction`: todos son del mismo instante. Con `sync: top` cada copia sigue apoyada en la misma base y solo lleva lo que la VM escribió, igual que en frío.
- **D3. Consistencia.** La copia queda como tras un corte de luz, igual que las copias en caliente. Congelar los sistemas de ficheros con el Guest Agent se hará a la vez para copias, instantáneas y clones.
- **D4. Clon enlazado:** sigue saliendo solo de una plantilla, que nunca está encendida.
- **D5. Si algo falla** (la VM se apaga a media copia, disco lleno) se cancelan los trabajos, QEMU suelta los ficheros y el clon se borra; la origen no se toca.

Límites conocidos: mientras se clona, la VM origen no admite otras operaciones (apagar, instantáneas), como al hacer una copia. El clon nace con la CPU y la RAM guardadas en la ficha, aunque la origen tenga cambios pendientes de un reinicio.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Agente, API y web | API con `FakeNode`, agente con QEMU real (dos discos, contenido comparado) |
| S2 | El e2e multinodo clona la VM encendida en otro nodo | CI |
| S3 | Cierre: README, sitio, openapi, versión 0.16.0 | CI e ISO en verde |
