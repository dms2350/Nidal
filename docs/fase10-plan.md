# Nidal: plan de la v0.10 (modelo de CPU por VM)

> Fecha: 2026-12-21. Punto de partida: v0.9.0 (`aec1037`).
> Objetivo: elegir el modelo de CPU de cada VM. `host` (la CPU del nodo tal cual) sigue siendo lo más rápido; un modelo genérico deja migrar en vivo entre nodos con CPUs distintas, que hasta ahora exigía la misma CPU en ambos.

## Decisiones

- **D1. Lista cerrada de modelos** de QEMU presentes en Debian 13 y en Ubuntu 24.04: `host` (por defecto), `qemu64` (vale en cualquier x86-64), `Nehalem` (SSE4.2 y POPCNT, suficiente para Windows 11), `Haswell-noTSX` (AVX2) y `EPYC`. Cualquier otro valor da 400. Nada de banderas sueltas (`+aes`): una lista corta se entiende mejor.
- **D2. Solo con la VM apagada** (409 si no). Con la VM en marcha, una migración en vivo arrancaría el destino con otro modelo que el origen.
- **D3. La columna `instances.cpu`** guarda el nombre; la especificación al agente lleva `None` con `host`, así los agentes antiguos ven lo mismo de siempre.
- **D4. Permisos.** Elegirlo al crear va con VM.Allocate; cambiarlo, con VM.Config.

## Pasos

| ID | Paso | Archivos principales | Pruebas |
|---|---|---|---|
| S1 | Migración 0026 `instances.cpu`; `cpu` en crear, PATCH, `Instance` e `InstanceSpec`; validación; `-cpu` en QEMU | `migrations/`, `nidal-common`, `api/instances.rs`, `nidal-agent/qemu.rs` | API con `FakeNode`, unidad |
| S2 | Web: selector de CPU al crear y en los ajustes de la VM (apagada), dato en la ficha, ayuda de migrar | `web/src/routes/` | `npm run check`, vitest |
| S3 | Cierre: README, sitio, openapi, versión 0.10.0 | `README*.md`, `docs/`, `Cargo.toml` | CI e ISO en verde |

Fuera de la v0.10: banderas de CPU sueltas, detectar el modelo común de varios nodos, cambiar el modelo con la VM encendida (cambios pendientes).
