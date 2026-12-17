//! Persistencia: SQLite con migraciones embebidas.

use std::path::Path;

use nidal_common::NetworkSpec;
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};

/// Abre (o crea) la base en `path` y aplica las migraciones pendientes.
pub async fn connect(path: &Path) -> Result<SqlitePool, sqlx::Error> {
    let opts = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new().connect_with(opts).await?;
    migrate(&pool).await?;
    Ok(pool)
}

pub async fn migrate(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    sqlx::migrate!("../../migrations").run(pool).await?;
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
    let prefix = row.cidr.split_once('/').map_or("24", |(_, p)| p);
    Ok(NetworkSpec {
        gateway_cidr: format!("{}/{prefix}", row.gateway),
        bridge: row.bridge,
        cidr: row.cidr,
    })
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

    #[tokio::test]
    async fn migrations_apply_twice() {
        let pool = memory_pool().await;
        migrate(&pool).await.unwrap();
        migrate(&pool).await.unwrap();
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
        let exempt = ["projects", "users", "sessions", "_sqlx_migrations"];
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
    async fn connect_creates_file_db() {
        let dir = tempfile::tempdir().unwrap();
        let pool = connect(&dir.path().join("nidal.db")).await.unwrap();
        assert!(default_network(&pool).await.is_ok());
    }
}
