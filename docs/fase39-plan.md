# Nidal: plan de la v0.39 (que no se llene el disco)

> Fecha: 2026-12-23. Punto de partida: v0.38.3 (`50e7556`).
> Objetivo: un disco lleno para todas las VMs del nodo, igual que la memoria antes de la v0.38.2. Avisar a tiempo y no llenarlo desde Nidal.

## Decisiones

- **D1. Se niega antes de empezar** lo que no cabe dejando 1 GiB libre. Lo comprueba el agente en `convert`, por donde pasan clonar, copiar, restaurar, importar y guardar como imagen: `qemu-img measure` dice cuánto ocupará el resultado, contando el disco base o sin él. Un VHDX no dice qué partes usa: cuenta lo que ocupa el fichero.
- **D2. Y se vigila mientras copia**, cada 2 s: si queda menos de 1 GiB, se corta y se borra lo hecho. Cubre lo que no se sabe de antemano (copias comprimidas e incrementales) y lo que escriban a la vez las VMs.
- **D3. Las subidas** las comprueba el control con su `Content-Length`; la migración en frío, el agente de destino con el tamaño de cada fichero.
- **D4. Avisos** `disk_low` y `memory_low` en el latido, con sus `disk_ok` y `memory_ok`, también del nodo local. Poco es menos de la décima parte, sin pasar de 20 GiB de disco ni de 1 GiB de RAM; se da por resuelto con la mitad más, para que no vaya y venga.
- **D5. En la web**, el panel y la página Nodos (`low_disk` y `low_memory` en `GET /api/nodes`), con o sin webhook.
- **D6. Sin migración ni cambios en el protocolo.** Un agente anterior no comprueba nada, pero sus avisos sí salen.

Fuera de la v0.39: avisos de los almacenes NFS, contar lo que aún pueden crecer los discos de las VMs, umbrales configurables. Con varios discos se comprueba cada uno al llegarle el turno, no la suma (salvo con la VM encendida).

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Agente: `ensure_space` y `copied_size` | unidad, prueba real del agente |
| S2 | Control: avisos y subidas | unidad |
| S3 | Web, README, versión 0.39.0 | CI e ISO en verde |
