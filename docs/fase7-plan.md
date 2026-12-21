# Nidal: plan de la v0.7 (cuotas de recursos)

> Fecha: 2026-12-21. Punto de partida: v0.6.0 (`1b6a69a`).
> Objetivo: que el administrador ponga un tope a lo que se puede repartir entre todas las VMs (vCPU, RAM y disco), para que quien tiene permiso de crear o agrandar VMs no se coma el host. Es la parte de «cuotas aplicadas en la API» de la fase 3.

## Decisiones

- **D1. Una cuota por proyecto**, guardada como JSON en `projects.quota` (`vcpus`, `memory_mb`, `disk_gb`; vacío = sin límite). Hoy solo existe `default`: es la cuota del centro de datos.
- **D2. Se cuenta lo asignado, no lo usado:** suma de vCPU y RAM de todas las VMs (encendidas o no) y del tamaño de todos sus discos (`volumes`).
- **D3. Solo se frena lo que crece.** Crear una VM, subirle CPU, RAM o disco y añadir un disco de datos dan 409 si pasarían la cuota. Bajar recursos o borrar siempre se puede, aunque ya se esté por encima (por ejemplo, tras bajar la cuota).
- **D4. Permisos.** Leer cuota y uso con Sys.Audit, cambiarla con Sys.Modify.

## Pasos

| ID | Paso | Archivos principales | Pruebas |
|---|---|---|---|
| Q1 | Migración 0022 `projects.quota`; `GET/PUT /api/quota` (cuota y uso); comprobación al crear, cambiar recursos y añadir discos | `migrations/`, `api/quota.rs`, `api/instances.rs`, `api/disks.rs` | test de API con `FakeNode` |
| Q2 | Web: página Cuotas (uso frente a límite, editar con Sys.Modify) | `web/src/routes/quota/` | `npm run check` |
| Q3 | Cierre: README, sitio, openapi, versión 0.7.0 | `README*.md`, `docs/`, `Cargo.toml` | CI e ISO en verde |

Fuera de la v0.7: cuotas por usuario, varios proyectos, límites de redes o de copias de seguridad, restaurar una copia que agranda el disco (no se comprueba).
