# Nidal: plan de la v0.6 (cortafuegos del centro de datos)

> Fecha: 2026-12-21. Punto de partida: v0.5.1 (`1c21300`).
> Objetivo: reglas de entrada que valgan para todas las VMs a la vez (por ejemplo, «SSH solo desde la red de administración»), sin repetirlas en cada VM. Es lo que espera quien viene de otro hipervisor con cortafuegos por clúster.

## Decisiones

- **D1. El agente no cambia.** El control antepone las reglas del centro de datos a las de cada VM con el cortafuegos activo y manda la lista junta, como hoy. En orden gana la primera que coincide: las del centro de datos mandan.
- **D2. Mismo formato que el de la VM.** Se guarda un `Firewall` (`enabled` y `rules`) en `projects.firewall` (JSON); se valida con `firewall_errors`. Apagado = no se anteponen.
- **D3. No enciende cortafuegos.** Una VM con su cortafuegos apagado sigue sin filtrar: activar el del centro de datos no corta de golpe todo el tráfico de las VMs.
- **D4. Permisos.** Leer con Sys.Audit, cambiar con Sys.Modify. Cada cambio se aplica en el acto en todos los nodos (`firewall::sync`).

## Pasos

| ID | Paso | Archivos principales | Pruebas |
|---|---|---|---|
| C1 | Migración 0021 `projects.firewall`; `GET/PUT /api/firewall`; `sync` antepone las reglas | `migrations/`, `api/firewall.rs` | test de API con `FakeNode` |
| C2 | Web: sección Cortafuegos en la página del centro de datos (mismo editor de reglas que la VM) | `web/src/routes/` | `npm run check` |
| C3 | Cierre: README, sitio, openapi, versión 0.6.0 | `README*.md`, `docs/`, `Cargo.toml` | CI e ISO en verde |

Fuera de la v0.6: reglas de salida, grupos de seguridad con nombre y alias de IP.
