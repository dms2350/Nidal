# Nidal: plan de la v0.12 (plantillas y clonado de VMs)

> Fecha: 2026-12-21. Punto de partida: v0.11.1 (`c470145`).
> Objetivo: preparar una VM una vez (sistema, paquetes, ajustes), marcarla como plantilla y sacar de ella VMs completas con un clic. Hasta ahora solo se podía guardar el disco como imagen y crear otra VM desde cero, perdiendo CPU, RAM, discos de datos y tarjetas de red.

## Decisiones

- **D1. Plantilla = marca en la VM** (`instances.template`, migración 0027), por `PATCH` con `{"template": true|false}`. Solo con la VM apagada (409 si no). Al marcarla se quitan el autoarranque y el estado deseado encendido.
- **D2. Una plantilla no se enciende** (409 al arrancar) ni tiene HA (409 al pedirla, y no se puede marcar como plantilla una VM con HA). Se puede volver a VM normal para actualizarla.
- **D3. Clonado completo** (`POST /api/instances/{id}/clone` con `{"name", "node"?}`, tarea `vm_clone`): de cualquier VM apagada, plantilla o no. La copia lleva CPU, RAM, modelo de CPU, firmware, bus, discos de datos (copiados), tarjetas extra y almacén. Cada tarjeta recibe una MAC nueva y, en la red interna, una IP nueva del IPAM; una IP fija de la red puente no se copia (la clonada pide DHCP).
- **D4. Discos.** El agente copia la carpeta de la VM origen (como `move_disks`) sin el seed de cloud-init ni las variables UEFI de instantáneas; el seed se regenera con el nombre y la MAC nuevos para que el invitado tome otra identidad. Las instantáneas no se copian.
- **D5. Mismo nodo.** El clon nace en el nodo de la origen (o con discos compartidos, en el nodo pedido). Clonar a otro nodo con disco local queda fuera.
- **D6. Permisos.** VM.Clone no existe: VM.Allocate global y VM.Audit sobre la origen. Cuenta en la cuota como una VM nueva.

## Pasos

| ID | Paso | Archivos principales | Pruebas |
|---|---|---|---|
| S1 | Marca de plantilla: migración, `template` en `UpdateInstanceRequest` e `Instance`, arrancar da 409, HA y plantilla se excluyen | `migrations/`, `nidal-common`, `api/instances.rs` | API con `FakeNode` |
| S2 | Clonado: `NodeApi::clone_instance` (agente, protocolo, `RemoteNode`, `FakeNode`) y `POST /api/instances/{id}/clone` | `nidal-agent`, `api/instances.rs` | unidad con carpetas temporales, API |
| S3 | Web: casilla «Plantilla» en ajustes, icono en el árbol, botón «Clonar» con nombre | `web/src` | `npm run check`, vitest |
| S4 | Cierre: README, sitio, openapi, versión 0.12.0 | `README*.md`, `docs/`, `Cargo.toml` | CI e ISO en verde |

Fuera de la v0.12: clones enlazados (qcow2 con respaldo en la plantilla), clonar una VM encendida, clonar a otro nodo con disco local.

## Clonar en otro nodo (D5)

`POST /api/instances/{id}/clone` acepta `node`. Si no es el de la origen, exige los discos en un almacén compartido y que el nodo tenga la imagen y los CD (409 si no). El nodo de la origen hace la copia en el almacén, el pedido la adopta y el primero la suelta, como en la migración en frío.

## v0.12.1

Una prueba con QEMU real mostró dos fallos del clonado, ya corregidos:

- El clon aplanaba la imagen base. `NodeApi::clone_vm_files` copia ahora los ficheros dentro del nodo y el disco del sistema sigue apoyado en su imagen (sustituye en el clonado a `copy_vm`, que queda para la migración en frío).
- El clon conservaba el `machine-id`. El seed lo renueva una vez si el disco ya arrancó en otra VM, y las tarjetas con DHCP se identifican por su MAC. Una VM sin cloud-init (sin claves SSH) no pasa por aquí: hay que cambiarlo a mano.
