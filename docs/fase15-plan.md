# Nidal: plan de la v0.15 (grupos de usuarios)

> Fecha: 2026-12-21. Punto de partida: v0.14.0 (`01d3108`).
> Objetivo: dar los mismos roles a varias personas de una vez, y quitárselos sacándolas del grupo.

## Decisiones

- **D1. Un grupo tiene miembros y roles** (para todo el nodo o para una VM). Los privilegios de un usuario son la unión de los suyos y los de sus grupos; un cambio vale desde la siguiente petición.
- **D2. Un grupo no puede tener el rol Administrator.** Gestionar usuarios se asigna siempre a la persona, y así se conserva la garantía de que siempre queda un administrador.
- **D3. Tablas propias** (`user_groups`, `group_members` y `group_acl`, migración 0030); `acl` no cambia.
- **D4. Borrar un grupo** quita sus roles a los miembros, que siguen existiendo. Un rol propio asignado a un grupo no se borra (409).
- **D5. Los grupos no se anidan.**

Fuera de esta versión: cambiar el nombre de un grupo y tomar los grupos de un directorio externo (LDAP).

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Migración, `load_grants` y API (`/api/groups`) | API |
| S2 | Web: grupos en Usuarios | `npm run check`, vitest |
| S3 | Cierre: README, sitio, openapi, versión 0.15.0 | CI e ISO en verde |
