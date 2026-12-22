-- Grupos de usuarios (v0.15): cada miembro suma a sus roles los del grupo.
CREATE TABLE user_groups (
    id         INTEGER NOT NULL PRIMARY KEY,
    project_id TEXT    NOT NULL REFERENCES projects (id),
    name       TEXT    NOT NULL UNIQUE COLLATE NOCASE
) STRICT;

CREATE TABLE group_members (
    user_id  TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    group_id INTEGER NOT NULL REFERENCES user_groups (id) ON DELETE CASCADE,
    PRIMARY KEY (user_id, group_id)
) STRICT;

CREATE TABLE group_acl (
    id         INTEGER NOT NULL PRIMARY KEY,
    project_id TEXT    NOT NULL REFERENCES projects (id),
    group_id   INTEGER NOT NULL REFERENCES user_groups (id) ON DELETE CASCADE,
    vm_id      TEXT    REFERENCES instances (id) ON DELETE CASCADE,
    role       TEXT    NOT NULL
) STRICT;
CREATE UNIQUE INDEX group_acl_unique ON group_acl (group_id, COALESCE(vm_id, ''), role);
