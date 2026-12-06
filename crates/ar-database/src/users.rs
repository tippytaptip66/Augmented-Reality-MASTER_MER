use crate::{Database, DbPool, map_db_err};
use ar_core::{ArError, ArResult, RoleName, UserSummary};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct AuthUserRow {
    pub id: String,
    pub email: String,
    pub username: String,
    pub password_hash: String,
    pub display_name: String,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct SessionRow {
    pub id: String,
    pub user_id: String,
    pub refresh_token_hash: String,
    pub token_family_id: String,
    pub csrf_token_hash: String,
    pub revoked_at: Option<DateTime<Utc>>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiKeyRow {
    pub id: String,
    pub owner_id: String,
    pub name: String,
    pub key_prefix: String,
    pub scopes_json: serde_json::Value,
    pub last_used_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditLogRow {
    pub id: String,
    pub actor_user_id: Option<String>,
    pub action: String,
    pub resource_type: String,
    pub resource_id: String,
    pub metadata_json: serde_json::Value,
    pub created_at: DateTime<Utc>,
}

macro_rules! on_pool_exec {
    ($db:expr, $p:ident => $body:expr) => {
        match $db.pool() {
            DbPool::Postgres($p) => $body,
            DbPool::Sqlite($p) => $body,
        }
    };
}

macro_rules! on_pool_map {
    ($db:expr, $p:ident => $query:expr, $r:ident => $map:expr) => {
        match $db.pool() {
            DbPool::Postgres($p) => $query.map(|$r| $map),
            DbPool::Sqlite($p) => $query.map(|$r| $map),
        }
    };
}

impl Database {
    pub async fn create_user(
        &self,
        email: &str,
        username: &str,
        password_hash: &str,
        display_name: &str,
        role: RoleName,
    ) -> ArResult<UserSummary> {
        let user_id = Uuid::now_v7().to_string();
        let now = Utc::now();
        let role_id = Uuid::new_v5(&Uuid::NAMESPACE_OID, role.as_str().as_bytes()).to_string();

        on_pool_exec!(self, pool => {
            let mut tx = pool.begin().await.map_err(map_db_err)?;
            sqlx::query(
                "INSERT INTO users (id, email, username, password_hash, display_name, is_active, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            )
            .bind(&user_id)
            .bind(email)
            .bind(username)
            .bind(password_hash)
            .bind(display_name)
            .bind(true)
            .bind(now)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(map_db_err)?;

            sqlx::query("INSERT INTO user_roles (user_id, role_id, assigned_at) VALUES ($1, $2, $3)")
                .bind(&user_id)
                .bind(&role_id)
                .bind(now)
                .execute(&mut *tx)
                .await
                .map_err(map_db_err)?;

            tx.commit().await.map_err(map_db_err)?;
        });

        Ok(UserSummary {
            id: user_id,
            email: email.to_string(),
            username: username.to_string(),
            display_name: display_name.to_string(),
            roles: vec![role.as_str().to_string()],
            created_at: now,
        })
    }

    pub async fn find_user_by_email(&self, email: &str) -> ArResult<Option<AuthUserRow>> {
        let res = on_pool_map!(
            self,
            pool => sqlx::query(
                "SELECT id, email, username, password_hash, display_name, is_active, created_at
                 FROM users WHERE (email = $1 OR LOWER(username) = $1) AND deleted_at IS NULL",
            )
            .bind(email)
            .fetch_optional(pool)
            .await
            .map_err(map_db_err)?,
            r => AuthUserRow {
                id: r.get("id"),
                email: r.get("email"),
                username: r.get("username"),
                password_hash: r.get("password_hash"),
                display_name: r.get("display_name"),
                is_active: r.get("is_active"),
                created_at: r.get("created_at"),
            }
        );
        Ok(res)
    }

    pub async fn get_user_summary(&self, user_id: &str) -> ArResult<UserSummary> {
        let (id, email, username, display_name, created_at) = on_pool_map!(
            self,
            pool => sqlx::query(
                "SELECT id, email, username, display_name, created_at
                 FROM users WHERE id = $1 AND deleted_at IS NULL AND is_active = $2",
            )
            .bind(user_id)
            .bind(true)
            .fetch_optional(pool)
            .await
            .map_err(map_db_err)?,
            r => (
                r.get::<String, _>("id"),
                r.get::<String, _>("email"),
                r.get::<String, _>("username"),
                r.get::<String, _>("display_name"),
                r.get::<DateTime<Utc>, _>("created_at"),
            )
        )
        .ok_or_else(|| ArError::NotFound("user not found".to_string()))?;

        let roles = self.get_user_roles(user_id).await?;
        Ok(UserSummary {
            id,
            email,
            username,
            display_name,
            roles,
            created_at,
        })
    }

    pub async fn get_user_roles(&self, user_id: &str) -> ArResult<Vec<String>> {
        let rows = on_pool_exec!(self, pool => {
            sqlx::query(
                "SELECT r.name FROM roles r
                 INNER JOIN user_roles ur ON ur.role_id = r.id
                 WHERE ur.user_id = $1",
            )
            .bind(user_id)
            .fetch_all(pool)
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(|r| r.get::<String, _>("name"))
            .collect::<Vec<_>>()
        });
        Ok(rows)
    }

    pub async fn set_user_role(&self, user_id: &str, role: RoleName) -> ArResult<Vec<String>> {
        let role_id = Uuid::new_v5(&Uuid::NAMESPACE_OID, role.as_str().as_bytes()).to_string();
        let now = Utc::now();
        on_pool_exec!(self, pool => {
            let mut tx = pool.begin().await.map_err(map_db_err)?;
            sqlx::query("DELETE FROM user_roles WHERE user_id = $1")
                .bind(user_id)
                .execute(&mut *tx)
                .await
                .map_err(map_db_err)?;
            sqlx::query("INSERT INTO user_roles (user_id, role_id, assigned_at) VALUES ($1, $2, $3)")
                .bind(user_id)
                .bind(&role_id)
                .bind(now)
                .execute(&mut *tx)
                .await
                .map_err(map_db_err)?;
            tx.commit().await.map_err(map_db_err)?;
        });
        self.get_user_roles(user_id).await
    }

    pub async fn update_user_display_name(
        &self,
        user_id: &str,
        display_name: &str,
    ) -> ArResult<UserSummary> {
        let now = Utc::now();
        on_pool_exec!(self, pool => {
            sqlx::query("UPDATE users SET display_name = $1, updated_at = $2 WHERE id = $3")
                .bind(display_name)
                .bind(now)
                .bind(user_id)
                .execute(pool)
                .await
                .map_err(map_db_err)?;
        });
        self.get_user_summary(user_id).await
    }

    pub async fn delete_user_account(&self, user_id: &str) -> ArResult<()> {
        on_pool_exec!(self, pool => {
            let mut tx = pool.begin().await.map_err(map_db_err)?;
            sqlx::query("DELETE FROM sessions WHERE user_id = $1")
                .bind(user_id)
                .execute(&mut *tx)
                .await
                .map_err(map_db_err)?;
            sqlx::query("DELETE FROM api_keys WHERE owner_id = $1")
                .bind(user_id)
                .execute(&mut *tx)
                .await
                .map_err(map_db_err)?;
            sqlx::query("DELETE FROM users WHERE id = $1")
                .bind(user_id)
                .execute(&mut *tx)
                .await
                .map_err(map_db_err)?;
            tx.commit().await.map_err(map_db_err)?;
        });
        Ok(())
    }

    pub async fn create_session(
        &self,
        user_id: &str,
        refresh_token_hash: &str,
        token_family_id: &str,
        csrf_token_hash: &str,
        user_agent: Option<&str>,
        ip_hash: Option<&str>,
        expires_at: DateTime<Utc>,
    ) -> ArResult<String> {
        let session_id = Uuid::now_v7().to_string();
        let now = Utc::now();
        on_pool_exec!(self, pool => {
            sqlx::query(
                "INSERT INTO sessions (id, user_id, refresh_token_hash, token_family_id, csrf_token_hash, user_agent, ip_hash, expires_at, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            )
            .bind(&session_id)
            .bind(user_id)
            .bind(refresh_token_hash)
            .bind(token_family_id)
            .bind(csrf_token_hash)
            .bind(user_agent)
            .bind(ip_hash)
            .bind(expires_at)
            .bind(now)
            .execute(pool)
            .await
            .map_err(map_db_err)?;
        });
        Ok(session_id)
    }

    pub async fn find_session_by_refresh_hash(
        &self,
        refresh_token_hash: &str,
    ) -> ArResult<Option<SessionRow>> {
        let row = on_pool_map!(
            self,
            pool => sqlx::query(
                "SELECT id, user_id, refresh_token_hash, token_family_id, csrf_token_hash, revoked_at, expires_at
                 FROM sessions WHERE refresh_token_hash = $1",
            )
            .bind(refresh_token_hash)
            .fetch_optional(pool)
            .await
            .map_err(map_db_err)?,
            r => SessionRow {
                id: r.get("id"),
                user_id: r.get("user_id"),
                refresh_token_hash: r.get("refresh_token_hash"),
                token_family_id: r.get("token_family_id"),
                csrf_token_hash: r.get("csrf_token_hash"),
                revoked_at: r.get("revoked_at"),
                expires_at: r.get("expires_at"),
            }
        );
        Ok(row)
    }

    pub async fn revoke_session(&self, session_id: &str) -> ArResult<()> {
        let now = Utc::now();
        on_pool_exec!(self, pool => {
            sqlx::query("UPDATE sessions SET revoked_at = $1 WHERE id = $2")
                .bind(now)
                .bind(session_id)
                .execute(pool)
                .await
                .map_err(map_db_err)?;
        });
        Ok(())
    }

    pub async fn revoke_token_family(&self, family_id: &str) -> ArResult<()> {
        let now = Utc::now();
        on_pool_exec!(self, pool => {
            sqlx::query("UPDATE sessions SET revoked_at = $1 WHERE token_family_id = $2 AND revoked_at IS NULL")
                .bind(now)
                .bind(family_id)
                .execute(pool)
                .await
                .map_err(map_db_err)?;
        });
        Ok(())
    }

    pub async fn create_api_key(
        &self,
        owner_id: &str,
        name: &str,
        key_prefix: &str,
        key_hash: &str,
        scopes: &[String],
        expires_at: Option<DateTime<Utc>>,
    ) -> ArResult<ApiKeyRow> {
        let id = Uuid::now_v7().to_string();
        let now = Utc::now();
        let scopes_json = serde_json::to_value(scopes).unwrap_or_else(|_| serde_json::json!([]));
        let scopes_str = scopes_json.to_string();
        on_pool_exec!(self, pool => {
            sqlx::query(
                "INSERT INTO api_keys (id, owner_id, name, key_prefix, key_hash, scopes_json, expires_at, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            )
            .bind(&id)
            .bind(owner_id)
            .bind(name)
            .bind(key_prefix)
            .bind(key_hash)
            .bind(&scopes_str)
            .bind(expires_at)
            .bind(now)
            .execute(pool)
            .await
            .map_err(map_db_err)?;
        });
        Ok(ApiKeyRow {
            id,
            owner_id: owner_id.to_string(),
            name: name.to_string(),
            key_prefix: key_prefix.to_string(),
            scopes_json,
            last_used_at: None,
            expires_at,
            revoked_at: None,
            created_at: now,
        })
    }

    pub async fn authenticate_api_key(&self, key_hash: &str) -> ArResult<Option<ApiKeyRow>> {
        let now = Utc::now();
        let opt = on_pool_map!(
            self,
            pool => sqlx::query(
                "SELECT id, owner_id, name, key_prefix, scopes_json, last_used_at, expires_at, revoked_at, created_at
                 FROM api_keys WHERE key_hash = $1 AND revoked_at IS NULL",
            )
            .bind(key_hash)
            .fetch_optional(pool)
            .await
            .map_err(map_db_err)?,
            r => {
                let scopes_str: String = r.get("scopes_json");
                ApiKeyRow {
                    id: r.get("id"),
                    owner_id: r.get("owner_id"),
                    name: r.get("name"),
                    key_prefix: r.get("key_prefix"),
                    scopes_json: serde_json::from_str(&scopes_str).unwrap_or_else(|_| serde_json::json!([])),
                    last_used_at: r.get("last_used_at"),
                    expires_at: r.get("expires_at"),
                    revoked_at: r.get("revoked_at"),
                    created_at: r.get("created_at"),
                }
            }
        );
        let Some(row) = opt else { return Ok(None) };
        if let Some(exp) = row.expires_at
            && exp < now
        {
            return Ok(None);
        }
        on_pool_exec!(self, pool => {
            let _ = sqlx::query("UPDATE api_keys SET last_used_at = $1 WHERE id = $2")
                .bind(now)
                .bind(&row.id)
                .execute(pool)
                .await;
        });
        Ok(Some(row))
    }

    pub async fn list_api_keys(&self, owner_id: &str) -> ArResult<Vec<ApiKeyRow>> {
        let rows = on_pool_exec!(self, pool => {
            sqlx::query(
                "SELECT id, owner_id, name, key_prefix, scopes_json, last_used_at, expires_at, revoked_at, created_at
                 FROM api_keys WHERE owner_id = $1 ORDER BY created_at DESC",
            )
            .bind(owner_id)
            .fetch_all(pool)
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(|r| {
                let s: String = r.get("scopes_json");
                ApiKeyRow {
                    id: r.get("id"),
                    owner_id: r.get("owner_id"),
                    name: r.get("name"),
                    key_prefix: r.get("key_prefix"),
                    scopes_json: serde_json::from_str(&s).unwrap_or_else(|_| serde_json::json!([])),
                    last_used_at: r.get("last_used_at"),
                    expires_at: r.get("expires_at"),
                    revoked_at: r.get("revoked_at"),
                    created_at: r.get("created_at"),
                }
            })
            .collect::<Vec<_>>()
        });
        Ok(rows)
    }

    pub async fn revoke_api_key(&self, key_id: &str, owner_id: &str) -> ArResult<()> {
        let now = Utc::now();
        let affected = on_pool_exec!(self, pool => {
            sqlx::query("UPDATE api_keys SET revoked_at = $1 WHERE id = $2 AND owner_id = $3")
                .bind(now)
                .bind(key_id)
                .bind(owner_id)
                .execute(pool)
                .await
                .map_err(map_db_err)?
                .rows_affected()
        });
        if affected == 0 {
            return Err(ArError::NotFound("API key not found".to_string()));
        }
        Ok(())
    }

    pub async fn record_audit_log(
        &self,
        actor_user_id: Option<&str>,
        action: &str,
        resource_type: &str,
        resource_id: &str,
        ip_hash: Option<&str>,
        metadata: serde_json::Value,
    ) -> ArResult<()> {
        let id = Uuid::now_v7().to_string();
        let now = Utc::now();
        let meta_str = metadata.to_string();
        on_pool_exec!(self, pool => {
            sqlx::query(
                "INSERT INTO audit_logs (id, actor_user_id, action, resource_type, resource_id, ip_hash, metadata_json, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            )
            .bind(&id)
            .bind(actor_user_id)
            .bind(action)
            .bind(resource_type)
            .bind(resource_id)
            .bind(ip_hash)
            .bind(&meta_str)
            .bind(now)
            .execute(pool)
            .await
            .map_err(map_db_err)?;
        });
        Ok(())
    }

    pub async fn list_audit_logs(&self, limit: i64) -> ArResult<Vec<AuditLogRow>> {
        let rows = on_pool_exec!(self, pool => {
            sqlx::query(
                "SELECT id, actor_user_id, action, resource_type, resource_id, metadata_json, created_at
                 FROM audit_logs ORDER BY created_at DESC LIMIT $1",
            )
            .bind(limit.clamp(1, 500))
            .fetch_all(pool)
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(|r| {
                let meta: String = r.get("metadata_json");
                AuditLogRow {
                    id: r.get("id"),
                    actor_user_id: r.get("actor_user_id"),
                    action: r.get("action"),
                    resource_type: r.get("resource_type"),
                    resource_id: r.get("resource_id"),
                    metadata_json: serde_json::from_str(&meta).unwrap_or_else(|_| serde_json::json!({})),
                    created_at: r.get("created_at"),
                }
            })
            .collect::<Vec<_>>()
        });
        Ok(rows)
    }

    pub async fn admin_overview_counts(&self) -> ArResult<serde_json::Value> {
        let (users_count, projects_count, experiences_count, jobs_count, scans_count): (
            i64,
            i64,
            i64,
            i64,
            i64,
        ) = on_pool_exec!(self, pool => {
            let u: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE deleted_at IS NULL")
                .fetch_one(pool).await.map_err(map_db_err)?;
            let p: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM projects")
                .fetch_one(pool).await.map_err(map_db_err)?;
            let e: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ar_experiences")
                .fetch_one(pool).await.map_err(map_db_err)?;
            let j: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM generation_jobs")
                .fetch_one(pool).await.map_err(map_db_err)?;
            let a: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM analytics_events")
                .fetch_one(pool).await.map_err(map_db_err)?;
            (u, p, e, j, a)
        });
        Ok(serde_json::json!({
            "users": users_count,
            "projects": projects_count,
            "experiences": experiences_count,
            "jobs": jobs_count,
            "analytics_events": scans_count,
        }))
    }
}
