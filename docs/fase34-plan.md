# Nidal: plan de la v0.34 (comprobar las copias)

> Fecha: 2026-12-22. Punto de partida: v0.33.0 (`ff65967`).
> Objetivo: saber que una copia sirve antes de necesitarla. Con las incrementales importa más: un fichero dañado estropea también las copias que parten de él.

## Decisiones

- **D1. Cada copia guarda la suma SHA-256 de sus ficheros en `<copia>.sha256`**, al lado y con el formato de `sha256sum`. Va en el almacén y no en la base de datos: así no cambia el protocolo entre nodos y se puede comprobar a mano con `sha256sum -c`.
- **D2. Comprobar mira la estructura de cada qcow2 (`qemu-img check`) y las sumas.** Las copias anteriores a la v0.34 no tienen sumas: solo se mira su estructura, y el registro de la tarea lo dice.
- **D3. De una incremental se comprueba toda la cadena**, de la más antigua a la más nueva, y cada copia queda apuntada con su resultado.
- **D4. Una copia dañada marca también las que parten de ella.** La copia siguiente de la tarea no parte de una dañada: es completa.
- **D5. No poder comprobar no es estar dañada.** Si el nodo no responde o el almacén no está montado, la tarea falla y la copia conserva su último resultado.
- **D6. Orden nueva entre nodos** (`VerifyBackup`): un nodo sin actualizar la rechaza. Comprobar no toca los ficheros ni bloquea la VM.
- **D7. Solo a mano, por ahora.** Comprobarlas de forma programada queda para la versión siguiente.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Agente: sumas al copiar, `verify` | unidad con qemu-img y real del agente |
| S2 | Control: migración 0039, `POST /api/backups/{id}/verify`, cadena | API |
| S3 | Web: columna y botón en Copias | check, vitest |
| S4 | Cierre: e2e, README, sitio, openapi, versión 0.34.0 | CI e ISO en verde |
