//! Persistencia: SQLite con migraciones embebidas.

use std::fs::Permissions;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use nidal_common::NetworkSpec;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::{Row, Sqlite, SqlitePool, Transaction};

/// Abre (o crea) la base en `path` y aplica las migraciones pendientes.
pub async fn connect(path: &Path) -> Result<SqlitePool, sqlx::Error> {
    let opts = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .foreign_keys(true);
    let existed = path.exists();
    if !existed {
        // Se crea ya en 0600: la base lleva hashes de contraseñas y tokens.
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
    }
    let pool = SqlitePoolOptions::new().connect_with(opts).await?;
    if existed {
        let dir = path.parent().unwrap_or(Path::new(".")).join("backups");
        if let Some(b) = backup_if_pending(&pool, &dir).await? {
            tracing::info!("copia de seguridad antes de migrar: {}", b.display());
        }
    }
    migrate(&pool).await?;
    harden(path)?;
    Ok(pool)
}

/// Transacción que lee y luego escribe. Con `begin`, si otra conexión escribe entre medias, SQLite
/// falla en el acto («database is locked») sin esperar; así toma el turno de escritura al empezar.
pub async fn begin_write(pool: &SqlitePool) -> Result<Transaction<'static, Sqlite>, sqlx::Error> {
    pool.begin_with("BEGIN IMMEDIATE").await
}

/// Si la base ya existía y hay migraciones sin aplicar, la copia con `VACUUM INTO` a
/// `<dir>/nidal-<unix>-pre-v<N>.db` (N = primera migración pendiente). Una base nueva (sin la
/// tabla `_sqlx_migrations`) no necesita copia.
pub async fn backup_if_pending(
    pool: &SqlitePool,
    dir: &Path,
) -> Result<Option<PathBuf>, sqlx::Error> {
    let applied: Vec<i64> = match sqlx::query("SELECT version FROM _sqlx_migrations WHERE success")
        .fetch_all(pool)
        .await
    {
        Ok(rows) => rows.iter().map(|r| r.get(0)).collect(),
        Err(sqlx::Error::Database(e)) if e.message().contains("no such table") => return Ok(None),
        Err(e) => return Err(e),
    };
    let Some(first) = sqlx::migrate!("../../migrations")
        .iter()
        .filter(|m| !m.migration_type.is_down_migration() && !applied.contains(&m.version))
        .map(|m| m.version)
        .min()
    else {
        return Ok(None);
    };
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, Permissions::from_mode(0o700))?;
    let secs = crate::auth::now();
    let file = dir.join(format!("nidal-{secs}-pre-v{first}.db"));
    sqlx::query("VACUUM INTO ?")
        .bind(file.to_string_lossy().into_owned())
        .execute(pool)
        .await?;
    Ok(Some(file))
}

/// Deja la base, sus `-wal`/`-shm` y los backups en 0600 (y `backups/` en 0700), también en
/// instalaciones que los crearon 0644.
fn harden(path: &Path) -> std::io::Result<()> {
    let chmod = |p: &Path, mode| match std::fs::set_permissions(p, Permissions::from_mode(mode)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        r => r,
    };
    for suffix in ["", "-wal", "-shm"] {
        let mut f = path.as_os_str().to_owned();
        f.push(suffix);
        chmod(Path::new(&f), 0o600)?;
    }
    let dir = path.parent().unwrap_or(Path::new(".")).join("backups");
    if let Ok(entries) = std::fs::read_dir(&dir) {
        chmod(&dir, 0o700)?;
        for e in entries {
            chmod(&e?.path(), 0o600)?;
        }
    }
    Ok(())
}

/// SHA-384 de la migración 12 publicada en la v0.3.4, antes de cambiar solo su comentario.
const OLD_0012_CHECKSUM: &str = "381C4C3F7C42558435EDDD3248C7A5B9017F1ED9E70B713CA5225283A776C5A99FB7979CB429F19ECABA0BF4BBAFE4BC";

pub async fn migrate(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let migrator = sqlx::migrate!("../../migrations");
    // sqlx se niega a seguir si una migración aplicada cambió: las bases de la v0.3.4 pasan al
    // checksum nuevo (el SQL es el mismo).
    if let Some(m) = migrator.iter().find(|m| m.version == 12) {
        let r = sqlx::query(
            "UPDATE _sqlx_migrations SET checksum = ? WHERE version = 12 AND hex(checksum) = ?",
        )
        .bind(m.checksum.as_ref())
        .bind(OLD_0012_CHECKSUM)
        .execute(pool)
        .await;
        match r {
            Err(sqlx::Error::Database(e)) if e.message().contains("no such table") => {}
            r => {
                r?;
            }
        }
    }
    migrator.run(pool).await?;
    Ok(())
}

/// Red `default` del proyecto `default`, en la forma que pide el agente.
pub async fn default_network(pool: &SqlitePool) -> Result<NetworkSpec, sqlx::Error> {
    let row = sqlx::query!(
        r#"SELECT bridge, cidr, gateway FROM networks WHERE name = 'default' AND project_id = ?"#,
        DEFAULT_PROJECT
    )
    .fetch_one(pool)
    .await?;
    Ok(nat_spec(row.bridge, row.cidr, &row.gateway))
}

fn nat_spec(bridge: String, cidr: String, gateway: &str) -> NetworkSpec {
    let prefix = cidr.split_once('/').map_or("24", |(_, p)| p);
    NetworkSpec {
        gateway_cidr: format!("{gateway}/{prefix}"),
        bridge,
        cidr,
        dns: vec![],
    }
}

/// Las demás redes internas.
pub async fn extra_nat_networks(pool: &SqlitePool) -> Result<Vec<NetworkSpec>, sqlx::Error> {
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT bridge, cidr, gateway FROM networks
         WHERE kind = 'nat' AND name <> 'default' AND project_id = ? ORDER BY name",
    )
    .bind(DEFAULT_PROJECT)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(bridge, cidr, gateway)| nat_spec(bridge, cidr, &gateway))
        .collect())
}

// Debe coincidir con nidal_common::DEFAULT_PROJECT_ID (lo comprueba un test).
const DEFAULT_PROJECT: &str = "00000000-0000-0000-0000-000000000001";

#[cfg(test)]
mod tests {
    use super::*;

    async fn memory_pool() -> SqlitePool {
        // Una sola conexión: cada conexión a `:memory:` sería una base distinta.
        SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap()
    }

    /// Una base de la v0.3.4 guarda el checksum viejo de la migración 12 y sigue migrando.
    #[tokio::test]
    async fn old_checksum_of_migration_12_is_accepted() {
        let pool = memory_pool().await;
        migrate(&pool).await.unwrap();
        sqlx::query("UPDATE _sqlx_migrations SET checksum = unhex(?) WHERE version = 12")
            .bind(OLD_0012_CHECKSUM)
            .execute(&pool)
            .await
            .unwrap();
        migrate(&pool).await.unwrap();
        let hex: String =
            sqlx::query_scalar("SELECT hex(checksum) FROM _sqlx_migrations WHERE version = 12")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_ne!(hex, OLD_0012_CHECKSUM);
    }

    #[tokio::test]
    async fn migrations_apply_twice() {
        let pool = memory_pool().await;
        migrate(&pool).await.unwrap();
        migrate(&pool).await.unwrap();
    }

    /// La migración 29 rehace `acl`: los permisos que había se conservan.
    #[tokio::test]
    async fn custom_roles_migration_keeps_the_grants() {
        let pool = memory_pool().await;
        let mut old = sqlx::migrate!("../../migrations");
        old.migrations.to_mut().retain(|m| m.version < 29);
        old.run(&pool).await.unwrap();
        for q in [
            "INSERT INTO users (id, username, password_hash, created_at) VALUES ('u', 'admin', '', 0)",
            "INSERT INTO acl (id, project_id, user_id, role)
             VALUES (7, '00000000-0000-0000-0000-000000000001', 'u', 'Administrator')",
        ] {
            sqlx::query(q).execute(&pool).await.unwrap();
        }
        migrate(&pool).await.unwrap();
        let rows: Vec<(i64, String, Option<String>, String)> =
            sqlx::query_as("SELECT id, user_id, vm_id, role FROM acl")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(rows, [(7, "u".into(), None, "Administrator".into())]);
    }

    /// Las VMs que ya había reciben su número por orden de creación, y sus copias el suyo.
    #[tokio::test]
    async fn existing_vms_get_a_number_by_age() {
        let pool = memory_pool().await;
        let mut old = sqlx::migrate!("../../migrations");
        old.migrations.to_mut().retain(|m| m.version < 74);
        old.run(&pool).await.unwrap();
        for (id, at) in [("nueva", 9), ("vieja", 1), ("media-1", 5), ("media-2", 5)] {
            let sql =
                "INSERT INTO images (id, project_id, name, format, path, size_bytes, created_at)
                         SELECT ?1, id, ?1, 'qcow2', ?1, 1, 0 FROM projects;";
            sqlx::query(sql).bind(id).execute(&pool).await.unwrap();
            let sql = "INSERT INTO instances (id, project_id, name, vcpus, memory_mb, firmware, image_id, disk_gb, cloud_user,
                         ssh_keys, desired_state, observed_state, created_at)
                         SELECT ?1, id, ?1, 1, 512, 'bios', ?1, 1, '', '[]', 'stopped', 'stopped', ?2 FROM projects";
            sqlx::query(sql)
                .bind(id)
                .bind(at)
                .execute(&pool)
                .await
                .unwrap();
        }
        let sql = "INSERT INTO backups (id, project_id, instance_id, instance_name, created_at, size_bytes, file, vcpus, memory_mb, disk_gb)
                     SELECT 'b', id, 'nueva', 'nueva', 0, 1, 'b', 1, 512, 1 FROM projects";
        sqlx::query(sql).execute(&pool).await.unwrap();
        migrate(&pool).await.unwrap();
        let got: Vec<(i64, String)> =
            sqlx::query_as("SELECT number, name FROM instances ORDER BY number")
                .fetch_all(&pool)
                .await
                .unwrap();
        let got: Vec<_> = got.iter().map(|(n, name)| (*n, name.as_str())).collect();
        assert_eq!(
            got,
            [
                (100, "vieja"),
                (101, "media-1"),
                (102, "media-2"),
                (103, "nueva")
            ]
        );
        let rest: (i64, i64) = sqlx::query_as(
            "SELECT last_number, (SELECT instance_number FROM backups) FROM projects",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(rest, (103, 103));
    }

    #[tokio::test]
    async fn default_project_and_network_exist() {
        let pool = memory_pool().await;
        migrate(&pool).await.unwrap();
        assert_eq!(
            DEFAULT_PROJECT,
            nidal_common::DEFAULT_PROJECT_ID.to_string()
        );
        let net = default_network(&pool).await.unwrap();
        assert_eq!(net.bridge, "nidalbr0");
        assert_eq!(net.cidr, "10.77.0.0/24");
        assert_eq!(net.gateway_cidr, "10.77.0.1/24");
    }

    #[tokio::test]
    async fn resource_tables_have_project_id() {
        let pool = memory_pool().await;
        migrate(&pool).await.unwrap();
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        // Los nodos son del clúster, no de un proyecto.
        let exempt = [
            "projects",
            "users",
            "sessions",
            // Cuelgan de `users`, como las sesiones.
            "user_totp",
            "recovery_codes",
            "nodes",
            "node_tokens",
            "node_metrics",
            "store_metrics",
            "backup_stores",
            "notify_targets",
            "metric_servers",
            "ha_rules",
            "ha_rule_vms",
            "ha_rule_nodes",
            // Cuelga de `instances`, aunque sin clave ajena.
            "replicas",
            // De un nodo, y de una VM con una carpeta suya.
            "shared_folders",
            "instance_folders",
            // Interna de la alta disponibilidad (una fila por VM recuperada y nodo caído).
            "ha_cleanup",
            // Cuelga de `instances`, que sí lo tiene.
            "vm_metrics",
            // Cuelga de `user_groups`, que sí lo tiene.
            "group_members",
            "_sqlx_migrations",
        ];
        let mut checked = 0;
        for t in tables.iter().filter(|t| !exempt.contains(&t.as_str())) {
            let has: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pragma_table_info(?) WHERE name = 'project_id'",
            )
            .bind(t)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(has, 1, "la tabla {t} no tiene project_id");
            checked += 1;
        }
        assert!(
            checked >= 7,
            "se esperaban las tablas de recursos, hay {checked}"
        );
    }

    #[tokio::test]
    async fn backup_is_made_only_when_migrations_are_pending() {
        let dir = tempfile::tempdir().unwrap();
        let backups = dir.path().join("backups");
        // (c) base nueva: sin tabla de migraciones, sin copia
        let fresh = memory_pool().await;
        assert!(backup_if_pending(&fresh, &backups).await.unwrap().is_none());
        // `VACUUM INTO` no hace nada con una base en memoria: se usa un fichero.
        let pool = connect(&dir.path().join("nidal.db")).await.unwrap();
        // todo aplicado: sin copia
        assert!(backup_if_pending(&pool, &backups).await.unwrap().is_none());
        assert!(!backups.exists());
        // (b) la versión 2 queda pendiente
        sqlx::query("DELETE FROM _sqlx_migrations WHERE version = 2")
            .execute(&pool)
            .await
            .unwrap();
        let file = backup_if_pending(&pool, &backups).await.unwrap().unwrap();
        assert!(file.to_string_lossy().ends_with("-pre-v2.db"), "{file:?}");
        assert!(file.metadata().unwrap().len() > 0);
    }

    #[tokio::test]
    async fn connect_makes_no_backup_for_new_or_up_to_date_dbs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nidal.db");
        drop(connect(&path).await.unwrap());
        drop(connect(&path).await.unwrap());
        assert!(!dir.path().join("backups").exists());
    }

    #[tokio::test]
    async fn db_files_and_backups_are_private() {
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nidal.db");
        drop(connect(&path).await.unwrap());
        assert_eq!(mode(&path), 0o600);
        // Instalación previa: base y backup creados 0644.
        let old = dir.path().join("backups");
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join("nidal-1-pre-v2.db"), b"x").unwrap();
        std::fs::set_permissions(&path, Permissions::from_mode(0o644)).unwrap();
        let _pool = connect(&path).await.unwrap();
        for p in [
            path.clone(),
            dir.path().join("nidal.db-wal"),
            dir.path().join("nidal.db-shm"),
        ] {
            if p.exists() {
                assert_eq!(mode(&p), 0o600, "{p:?}");
            }
        }
        assert_eq!(mode(&old), 0o700);
        assert_eq!(mode(&old.join("nidal-1-pre-v2.db")), 0o600);
    }

    /// Con `pool.begin()` la escritura de `tx` da «database is locked».
    #[tokio::test]
    async fn a_write_in_between_does_not_break_a_read_then_write() {
        let dir = tempfile::tempdir().unwrap();
        let pool = connect(&dir.path().join("nidal.db")).await.unwrap();
        let insert =
            "INSERT INTO users (id, username, password_hash, created_at) VALUES (?1, ?1, '', 0)";
        let mut tx = begin_write(&pool).await.unwrap();
        let _: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        let other = tokio::spawn({
            let pool = pool.clone();
            async move { sqlx::query(insert).bind("otra").execute(&pool).await }
        });
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        sqlx::query(insert)
            .bind("tx")
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        other.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn connect_creates_file_db() {
        let dir = tempfile::tempdir().unwrap();
        let pool = connect(&dir.path().join("nidal.db")).await.unwrap();
        assert!(default_network(&pool).await.is_ok());
    }
}
