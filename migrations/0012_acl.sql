-- Permisos al estilo Proxmox: un usuario recibe un rol (conjunto fijo de privilegios, definido en
-- el código) para todo el nodo (vm_id NULL, la ruta «/») o para una VM («/vms/<id>»).
CREATE TABLE acl (
    id         INTEGER NOT NULL PRIMARY KEY,
    project_id TEXT    NOT NULL REFERENCES projects (id),
    user_id    TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    vm_id      TEXT    REFERENCES instances (id) ON DELETE CASCADE,
    role       TEXT    NOT NULL CHECK (role IN ('Administrator', 'VMAdmin', 'VMUser', 'Auditor', 'DatastoreAdmin'))
) STRICT;
CREATE UNIQUE INDEX acl_unique ON acl (user_id, COALESCE(vm_id, ''), role);

-- Hasta ahora todos los usuarios eran administradores: lo siguen siendo.
INSERT INTO acl (project_id, user_id, vm_id, role)
    SELECT '00000000-0000-0000-0000-000000000001', id, NULL, 'Administrator' FROM users;
