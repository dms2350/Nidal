-- Roles propios (v0.14): `privileges` es una lista JSON de nombres de privilegio. Los predefinidos
-- siguen en el código.
CREATE TABLE roles (
    name       TEXT NOT NULL PRIMARY KEY COLLATE NOCASE,
    project_id TEXT NOT NULL REFERENCES projects (id),
    privileges TEXT NOT NULL
) STRICT;

-- La tabla `acl` se rehace sin el CHECK que solo admitía los roles predefinidos.
CREATE TABLE acl_new (
    id         INTEGER NOT NULL PRIMARY KEY,
    project_id TEXT    NOT NULL REFERENCES projects (id),
    user_id    TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    vm_id      TEXT    REFERENCES instances (id) ON DELETE CASCADE,
    role       TEXT    NOT NULL
) STRICT;
INSERT INTO acl_new (id, project_id, user_id, vm_id, role)
    SELECT id, project_id, user_id, vm_id, role FROM acl;
DROP TABLE acl;
ALTER TABLE acl_new RENAME TO acl;
CREATE UNIQUE INDEX acl_unique ON acl (user_id, COALESCE(vm_id, ''), role);
