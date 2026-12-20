# Nidal: plan de la v0.4 (multinodo)

> Fuente: sección "Fase 4" de `docs/nidal_arquitectura_y_roadmap.md`. Fecha: 2026-12-20. Punto de partida: v0.3.5 (`eb8855c`).
> Objetivo: gestionar varios nodos desde un único plano de control, sin perder lo que hace ligero a Nidal: un solo binario, SQLite y nada que configurar a mano.

## Decisiones

- **D1. Transporte: HTTPS + mTLS con JSON, no gRPC.** Ya usamos axum, rustls y reqwest; `tonic` y protobuf añadirían una cadena de compilación y otro estilo de API para lo mismo. Los flujos (subida de ISOs, consolas) van como cuerpos en streaming y WebSocket, igual que hoy en la API pública.
- **D2. Un binario, dos papeles.** `nidal-server` sigue siendo control + agente local. Un nodo secundario ejecuta `nidal-server --agent-only`: solo expone el `NodeApi` por mTLS, sin web, sin DB de control.
- **D3. Base de datos: SQLite en el nodo de control.** El plano de control es un punto único de fallo (sin HA en la v0.4); si cae, las VMs de los demás nodos siguen encendidas, solo se pierde la gestión hasta que vuelva.
- **D4. El trait `NodeApi` no cambia.** `RemoteNode` lo implementa por HTTPS; el control elige qué `Arc<dyn NodeApi>` usar según el `node_id` de cada VM. El nodo local se llama `local` y existe siempre.
- **D5. Registro con token de un solo uso.** El control tiene una CA propia; `nidal-cli node join <url> <token>` en el nodo nuevo genera su clave, el control firma su certificado y guarda la huella. Sin token válido no hay certificado.
- **D6. Redes.** En la v0.4 cada nodo tiene su propia red NAT y su puente `lan`; no hay red overlay entre nodos (queda para después). Las IPs fijas se reservan por nodo.
- **D7. Migración en frío** (VM apagada: copia de discos y recreación en el destino). La migración en vivo no entra; la CPU sigue en `host` por defecto.

## Pasos

Cada paso termina con pruebas, commit y push; la CI tiene que quedar en verde.

| ID | Paso | Archivos principales | Pruebas |
|---|---|---|---|
| M1 | Tabla `nodes` (con el nodo `local`), columna `instances.node_id` y `GET /api/v1/nodes` | `migrations/0015_nodes.sql`, `api/nodes.rs` | test de API: lista con `local` |
| M2 | `AppState` con un mapa de nodos; `state.node_of(id)` en lugar de `state.node` en las rutas de VM y en el reconciliador | `lib.rs`, `api/*.rs`, `reconcile.rs` | los tests actuales, más un `FakeNode` por nodo |
| M3 | Modo `--agent-only`: rutas HTTP para cada método de `NodeApi`, protegidas con mTLS | `nidal-server`, `nidal-agent/src/remote.rs` | test de ida y vuelta con certificados de prueba |
| M4 | `RemoteNode`: cliente reqwest con certificado de cliente que implementa `NodeApi` | `nidal-control/src/remote.rs` | mismo test contra el servidor de M3 |
| M5 | CA del control, tokens de un solo uso y `nidal-cli node join` | `nidal-control/src/ca.rs`, `nidal-cli` | token caducado o repetido rechazado |
| M6 | Elegir nodo al crear la VM: el indicado, o el de más RAM libre | `api/instances.rs` | test del planificador (función pura) |
| M7 | Web: página de nodos, columna de nodo en la lista y selector en el asistente | `web/src/routes/nodes`, `vms/new` | vitest y `npm run check` |
| M8 | Migración en frío entre nodos como tarea con progreso | `api/instances.rs`, `tasks.rs` | e2e con dos agentes en el mismo host |
| M9 | e2e multinodo en CI (dos agentes en puertos y directorios distintos) y cierre: README, web y versión 0.4.0 | `tests/`, `README*.md`, `docs/` | CI e ISO en verde |

Fuera de la v0.4: red overlay entre nodos, HA del control, almacenamiento compartido, migración en vivo y permisos por nodo.
