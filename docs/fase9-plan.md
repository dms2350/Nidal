# Nidal: plan de la v0.9 (alta disponibilidad básica)

> Fecha: 2026-12-21. Punto de partida: v0.8.0 (`d1a239a`).
> Objetivo: si un nodo secundario deja de responder, sus VMs marcadas como HA (con discos en un almacén NFS compartido) se encienden solas en otro nodo, sin riesgo de que la misma VM corra dos veces.

## Decisiones

- **D1. Solo VMs con discos compartidos.** `instances.ha` (falso por defecto) solo se puede activar si `store` no es `local`: sin discos compartidos no hay nada que encender en otro nodo.
- **D2. HA se cambia con la VM apagada** (409 si no). Así el agente sabe desde el arranque si debe cercarla (D3) y nunca hay una VM HA encendida sin cerco.
- **D3. Autocerco en el agente.** Un agente `--agent-only` apunta la hora de la última llamada del control. Si pasan **60 s** sin ninguna, destruye las VMs vivas marcadas como HA (marca `ha` en el directorio de la VM, escrita al arrancarla). Un nodo aislado del control deja de escribir en los discos antes de que otro nodo los abra. Además QEMU bloquea los ficheros de disco (bloqueos de NFSv4).
- **D4. Latido del control.** Una tarea aparte (no la reconciliación, que puede tardar con un NAS lento) llama cada **10 s** a cada nodo remoto (`ListLive`, tiempo máximo 5 s) y guarda en memoria desde cuándo no responde. El listado de nodos lo muestra (`online`, `down_since`).
- **D5. Recuperación a los 120 s** sin respuesta (doble del cerco): cada VM HA con estado deseado «encendida» del nodo caído se adopta y arranca en el nodo en línea con menos VMs; si falla, se prueba el siguiente y, si no queda ninguno, se reintenta en la siguiente vuelta. Se apunta en el historial (`ha_recover`) y se crea una tarea visible.
- **D6. Limpieza al volver.** Al recuperar una VM se apunta `(vm, nodo caído)`; cuando ese nodo vuelve a responder, el control le pide `release_instance` (quita unidad, tap y enlace, sin tocar discos) y borra la fila.
- **D7. Las VMs del nodo del control no se protegen.** Si cae el nodo del control no hay quien recupere nada (un solo control). Se documenta; el control nunca se cerca a sí mismo.
- **D8. Permisos.** Cambiar HA pide VM.Config sobre la VM; la recuperación la hace el sistema.

## Pasos

| ID | Paso | Archivos principales | Pruebas |
|---|---|---|---|
| S1 | Migración 0024 `instances.ha`; `ha` en `UpdateInstanceRequest`, `Instance` e `InstanceSpec`; 400 con disco local, 409 con la VM encendida | `migrations/`, `nidal-common/model.rs`, `api/instances.rs` | API con `FakeNode` |
| S2 | Agente: marca `ha` al arrancar; capa que apunta la última llamada del control; autocerco en `--agent-only` | `nidal-agent/lib.rs`, `remote.rs`, `nidal-server/main.rs` | unidad con reloj inyectado |
| S3 | Control: latido cada 10 s y `online`/`down_since` en `GET /api/nodes`; web muestra el estado del nodo | `nidal-control/lib.rs`, `api/node.rs`, `web/` | API con `FakeNode` caído |
| S4 | Control: recuperación de VMs HA de un nodo caído (tarea `vm_ha_recover`) | `nidal-control/reconcile.rs` o `ha.rs` | API con `FakeNode` |
| S5 | Control: limpieza en el nodo que vuelve (tabla `ha_cleanup`) | `migrations/`, `ha.rs` | API con `FakeNode` |
| S6 | Web: casilla HA en Opciones (con almacén compartido y VM apagada), insignia HA | `web/src/routes/` | `npm run check`, vitest |
| S7 | Cierre: README, sitio, openapi, versión 0.9.0 | `README*.md`, `docs/`, `Cargo.toml` | CI e ISO en verde |

Fuera de la v0.9: cerco por hardware (IPMI) o watchdog del núcleo, grupos y prioridades de HA, varios planos de control, HA con discos locales.
