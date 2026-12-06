pub mod assets;
pub mod experiences;
pub mod jobs;
pub mod projects;
pub mod users;

use ar_core::{ArError, ArResult, RoleName};
use chrono::Utc;
use sqlx::{PgPool, SqlitePool, postgres::PgPoolOptions, sqlite::SqlitePoolOptions};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum DbPool {
    Postgres(PgPool),
    Sqlite(SqlitePool),
}

#[derive(Debug, Clone)]
pub struct Database {
    pool: DbPool,
}

impl Database {
    pub async fn connect(database_url: &str, max_connections: u32) -> ArResult<Self> {
        if database_url.starts_with("postgres://") || database_url.starts_with("postgresql://") {
            let pool = PgPoolOptions::new()
                .max_connections(max_connections.max(2))
                .connect(database_url)
                .await
                .map_err(|e| ArError::Database(format!("postgres connect failed: {e}")))?;
            Ok(Self {
                pool: DbPool::Postgres(pool),
            })
        } else {
            if let Some(path) = database_url
                .strip_prefix("sqlite://")
                .map(|s| s.split('?').next().unwrap_or(s))
                && !path.is_empty()
                && path != ":memory:"
                && let Some(parent) = std::path::Path::new(path).parent()
                && !parent.as_os_str().is_empty()
            {
                let _ = std::fs::create_dir_all(parent);
            }
            let pool = SqlitePoolOptions::new()
                .max_connections(max_connections.max(1))
                .connect(database_url)
                .await
                .map_err(|e| ArError::Database(format!("sqlite connect failed: {e}")))?;
            Ok(Self {
                pool: DbPool::Sqlite(pool),
            })
        }
    }

    pub fn pool(&self) -> &DbPool {
        &self.pool
    }

    pub fn is_postgres(&self) -> bool {
        matches!(self.pool, DbPool::Postgres(_))
    }

    /// Execute initial schema migrations and seed default RBAC roles/permissions idempotently.
    pub async fn migrate(&self) -> ArResult<()> {
        match &self.pool {
            DbPool::Postgres(pool) => {
                let sql = include_str!("../../../migrations/postgres/0001_initial.sql");
                sqlx::raw_sql(sql)
                    .execute(pool)
                    .await
                    .map_err(|e| ArError::Database(format!("postgres migration failed: {e}")))?;
            }
            DbPool::Sqlite(pool) => {
                let sql = include_str!("../../../migrations/sqlite/0001_initial.sql");
                sqlx::raw_sql(sql)
                    .execute(pool)
                    .await
                    .map_err(|e| ArError::Database(format!("sqlite migration failed: {e}")))?;
            }
        }
        self.seed_default_rbac().await?;
        Ok(())
    }

    pub async fn health_check(&self) -> ArResult<()> {
        match &self.pool {
            DbPool::Postgres(pool) => {
                sqlx::query("SELECT 1")
                    .execute(pool)
                    .await
                    .map_err(|e| ArError::Database(e.to_string()))?;
            }
            DbPool::Sqlite(pool) => {
                sqlx::query("SELECT 1")
                    .execute(pool)
                    .await
                    .map_err(|e| ArError::Database(e.to_string()))?;
            }
        }
        Ok(())
    }

    async fn seed_default_rbac(&self) -> ArResult<()> {
        let roles = [
            (RoleName::Admin, "Full administrative access"),
            (RoleName::Creator, "Standard creator access"),
            (RoleName::Viewer, "Read-only viewer access"),
            (RoleName::ApiService, "Programmatic API service account"),
        ];
        for (role, desc) in roles {
            let role_id = Uuid::new_v5(&Uuid::NAMESPACE_OID, role.as_str().as_bytes()).to_string();
            match &self.pool {
                DbPool::Postgres(p) => {
                    sqlx::query(
                        "INSERT INTO roles (id, name, description) VALUES ($1, $2, $3) ON CONFLICT (name) DO NOTHING",
                    )
                    .bind(&role_id)
                    .bind(role.as_str())
                    .bind(desc)
                    .execute(p)
                    .await
                    .map_err(map_db_err)?;
                }
                DbPool::Sqlite(p) => {
                    sqlx::query(
                        "INSERT INTO roles (id, name, description) VALUES ($1, $2, $3) ON CONFLICT (name) DO NOTHING",
                    )
                    .bind(&role_id)
                    .bind(role.as_str())
                    .bind(desc)
                    .execute(p)
                    .await
                    .map_err(map_db_err)?;
                }
            }
            for perm in role.permissions() {
                let perm_id =
                    Uuid::new_v5(&Uuid::NAMESPACE_OID, perm.code().as_bytes()).to_string();
                match &self.pool {
                    DbPool::Postgres(p) => {
                        sqlx::query("INSERT INTO permissions (id, code, description) VALUES ($1, $2, $3) ON CONFLICT (code) DO NOTHING")
                            .bind(&perm_id).bind(perm.code()).bind(perm.code())
                            .execute(p).await.map_err(map_db_err)?;
                        sqlx::query("INSERT INTO role_permissions (role_id, permission_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
                            .bind(&role_id).bind(&perm_id)
                            .execute(p).await.map_err(map_db_err)?;
                    }
                    DbPool::Sqlite(p) => {
                        sqlx::query("INSERT INTO permissions (id, code, description) VALUES ($1, $2, $3) ON CONFLICT (code) DO NOTHING")
                            .bind(&perm_id).bind(perm.code()).bind(perm.code())
                            .execute(p).await.map_err(map_db_err)?;
                        sqlx::query("INSERT INTO role_permissions (role_id, permission_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
                            .bind(&role_id).bind(&perm_id)
                            .execute(p).await.map_err(map_db_err)?;
                    }
                }
            }
        }
        Ok(())
    }

    pub async fn purge_expired_retention(&self) -> ArResult<u64> {
        let cutoff_sessions = Utc::now() - chrono::Duration::days(30);
        let now = Utc::now();
        let total = match &self.pool {
            DbPool::Postgres(p) => {
                let r1 = sqlx::query(
                    "DELETE FROM sessions WHERE (revoked_at IS NOT NULL AND revoked_at < $1) OR expires_at < $1",
                )
                .bind(cutoff_sessions)
                .execute(p)
                .await
                .map_err(map_db_err)?;
                let r2 = sqlx::query(
                    "DELETE FROM uploads WHERE status != 'completed' AND expires_at < $1",
                )
                .bind(now)
                .execute(p)
                .await
                .map_err(map_db_err)?;
                r1.rows_affected() + r2.rows_affected()
            }
            DbPool::Sqlite(p) => {
                let r1 = sqlx::query(
                    "DELETE FROM sessions WHERE (revoked_at IS NOT NULL AND revoked_at < $1) OR expires_at < $1",
                )
                .bind(cutoff_sessions)
                .execute(p)
                .await
                .map_err(map_db_err)?;
                let r2 = sqlx::query(
                    "DELETE FROM uploads WHERE status != 'completed' AND expires_at < $1",
                )
                .bind(now)
                .execute(p)
                .await
                .map_err(map_db_err)?;
                r1.rows_affected() + r2.rows_affected()
            }
        };
        Ok(total)
    }
}

pub(crate) fn map_db_err(e: sqlx::Error) -> ArError {
    match &e {
        sqlx::Error::RowNotFound => ArError::NotFound("record not found".to_string()),
        sqlx::Error::Database(db_err) => {
            let msg = db_err.message();
            if msg.contains("UNIQUE") || msg.contains("duplicate key") {
                ArError::Conflict(msg.to_string())
            } else {
                ArError::Database(msg.to_string())
            }
        }
        _ => ArError::Database(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sqlite_migrations_and_rbac_seed_succeed() {
        let db = Database::connect("sqlite::memory:", 1).await.unwrap();
        db.migrate().await.unwrap();
        db.health_check().await.unwrap();
    }
}
