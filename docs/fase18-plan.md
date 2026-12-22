# Nidal: plan de la v0.18 (copias e instantáneas de todos los discos)

> Fecha: 2026-12-21. Punto de partida: v0.17.0 (`e75073a`).
> Objetivo: que una copia de seguridad o una instantánea guarde la VM entera, no solo el disco del sistema.

## Decisiones

- **D1. Siempre todos los discos.** Sin casilla por disco. Con la VM encendida, todos son del mismo instante (una `transaction` de QEMU), con el invitado congelado si tiene Guest Agent.
- **D2. Un fichero por disco.** El del sistema conserva su nombre (`<copia>.qcow2`) y cada disco de datos va al lado (`<copia>.diskN.qcow2`). Se publican todos o ninguno. `backups.data_disks` (migración 0031) guarda qué discos lleva la copia y su tamaño.
- **D3. Restaurar nunca borra un disco.** Vuelven los discos que hay en la copia; uno que se quitó se crea de nuevo (cuenta para la cuota). Los que no estén en ella, como en las copias anteriores a esta versión, se quedan como están. Si falta algún fichero de la copia, no se toca nada.
- **D4. Instantáneas anteriores.** Volver a una o borrarla actúa sobre los discos que la tienen. Los de datos que no la tienen se quedan como están.
- **D5. Quitar un disco de datos con instantáneas da 409.** Si no, la instantánea quedaría incompleta sin avisar; es la misma regla que al agrandar el disco del sistema.
- **D6. Copia a imagen, un disco cada vez.** `disk` elige cuál (0, el del sistema, por defecto): así se rescatan los datos de una VM borrada.
- **D7. Nodos sin actualizar.** Las órdenes entre el control y los nodos cambian de nombre: un nodo antiguo las rechaza en vez de guardar solo el disco del sistema y darlo por completo.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Agente: copia, restauración, borrado e instantáneas de todos los discos | `qemu-img` real y prueba del agente con QEMU |
| S2 | Control: migración 0031, tamaños al restaurar, cuota, `disk` al pasar a imagen | API |
| S3 | Web, e2e multinodo con un disco de datos y cierre: README, sitio, openapi, versión 0.18.0 | CI e ISO en verde |
