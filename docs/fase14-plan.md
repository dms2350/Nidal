# Nidal: plan de la v0.14 (roles personalizados)

> Fecha: 2026-12-21. Punto de partida: v0.13.0 (`6ecf4b8`).
> Objetivo: que el administrador combine privilegios en roles propios cuando los cinco predefinidos no encajan (por ejemplo, «solo consola» o «instantáneas y copias»).

## Decisiones

- **D1. Los roles predefinidos siguen en el código** y no se cambian ni se borran. Los propios van en la tabla `roles` (migración 0029); su nombre no puede repetir uno existente, sin distinguir mayúsculas.
- **D2. `User.Modify` no se puede dar en un rol propio.** Quien gestiona usuarios puede asignarse cualquier rol, así que equivale a ser administrador; además se conserva la garantía de que siempre queda uno.
- **D3. Un rol se asigna igual que los demás:** para todo el nodo o para una VM. Cambiar sus privilegios vale desde la siguiente petición de quien lo tenga.
- **D4. Un rol asignado no se borra** (409): primero se quita a sus usuarios.
- **D5. Un nombre de rol desconocido en `acl` no da ningún privilegio**, en vez de dar error.

Fuera de esta versión: grupos de usuarios.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Migración, `perm.rs` y API (`POST /api/roles`, `PUT` y `DELETE /api/roles/{role}`) | API y migración con permisos ya asignados |
| S2 | Web: crear, editar y borrar roles en Usuarios | `npm run check`, vitest |
| S3 | Cierre: README, sitio, openapi, versión 0.14.0 | CI e ISO en verde |
