# Nidal: plan de la v0.32 (instantáneas con las variables UEFI y el TPM)

> Fecha: 2026-12-22. Punto de partida: v0.31.0 (`f96923a`).
> Objetivo: que volver a una instantánea devuelva la VM entera, como ya hace restaurar una copia desde la v0.26. Hasta ahora volvían los discos, pero no las claves del TPM ni las variables UEFI de entonces.

## Decisiones

- **D1. En la carpeta de la VM, `snapshots/<nombre>/`** con los ficheros de `VM_STATE_FILES` que tenga. Al mover los discos de almacén viajan con ellos, y al borrar la VM se borran.
- **D2. Con la VM encendida se leen justo antes de la instantánea de los discos**, con `copy_state` (como en las copias). Si algo falla, no queda nada a medias.
- **D3. Volver devuelve lo que la instantánea lleva**; lo que no lleva (es anterior a esta versión, o el TPM se añadió después) se queda como está. Los ajustes de la VM no cambian.
- **D4. Primero se preparan los ficheros y después se tocan los discos**: si no hay sitio, la VM sigue como estaba.
- **D5. Sin cambios en la base de datos ni en el protocolo entre nodos.** Un nodo sin actualizar hace instantáneas solo de los discos.
- **D6. Migración en vivo: el origen no se suelta hasta que el destino dice que cargó la VM entera.** Hasta entonces nadie la ha reanudado allí, así que si falla vuelve a seguir en el origen. Después de reanudarla en el destino ya no se vuelve atrás: podría haber escrito en los discos.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Agente: guardar, devolver y borrar el estado de cada instantánea | unidades, e2e |
| S2 | Control: esperar a que el destino cargue la VM | API, real del agente |
| S3 | Cierre: textos, README, sitio, versión 0.32.0 | CI e ISO en verde |
