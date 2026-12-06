use crate::{Database, DbPool, map_db_err};
use ar_core::{ArError, ArResult, ProjectRecord};
use chrono::Utc;
use sqlx::Row;
use uuid::Uuid;

macro_rules! on_pool_exec {
    ($db:expr, $p:ident => $body:expr) => {
        match $db.pool() {
            DbPool::Postgres($p) => $body,
            DbPool::Sqlite($p) => $body,
        }
    };
}

macro_rules! map_project_row {
    ($r:expr) => {
        ProjectRecord {
            id: $r.get("id"),
            owner_id: $r.get("owner_id"),
            organization_id: $r.get("organization_id"),
            name: $r.get("name"),
            slug: $r.get("slug"),
            description: $r.get("description"),
            visibility: $r.get("visibility"),
            active_version_id: $r.get("active_version_id"),
            created_at: $r.get("created_at"),
            updated_at: $r.get("updated_at"),
        }
    };
}

impl Database {
    pub async fn create_project(
        &self,
        owner_id: &str,
        name: &str,
        slug: &str,
        description: &str,
        visibility: &str,
    ) -> ArResult<ProjectRecord> {
        let project_id = Uuid::now_v7().to_string();
        let version_id = Uuid::now_v7().to_string();
        let now = Utc::now();

        on_pool_exec!(self, pool => {
            let mut tx = pool.begin().await.map_err(map_db_err)?;
            sqlx::query(
                "INSERT INTO projects (id, owner_id, name, slug, description, visibility, active_version_id, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            )
            .bind(&project_id)
            .bind(owner_id)
            .bind(name)
            .bind(slug)
            .bind(description)
            .bind(visibility)
            .bind(&version_id)
            .bind(now)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(map_db_err)?;

            sqlx::query(
                "INSERT INTO project_versions (id, project_id, version_number, summary, created_by, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6)",
            )
            .bind(&version_id)
            .bind(&project_id)
            .bind(1_i32)
            .bind("Initial version")
            .bind(owner_id)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(map_db_err)?;

            tx.commit().await.map_err(map_db_err)?;
        });

        Ok(ProjectRecord {
            id: project_id,
            owner_id: owner_id.to_string(),
            organization_id: None,
            name: name.to_string(),
            slug: slug.to_string(),
            description: description.to_string(),
            visibility: visibility.to_string(),
            active_version_id: Some(version_id),
            created_at: now,
            updated_at: now,
        })
    }

    pub async fn list_projects_for_user(&self, owner_id: &str) -> ArResult<Vec<ProjectRecord>> {
        let list = on_pool_exec!(self, pool => {
            sqlx::query(
                "SELECT p.id, p.owner_id, p.organization_id, p.name, p.slug, p.description, p.visibility, p.active_version_id, p.created_at, p.updated_at
                 FROM projects p
                 LEFT JOIN organization_members om ON om.organization_id = p.organization_id AND om.user_id = $1
                 WHERE p.owner_id = $1 OR om.user_id IS NOT NULL
                 ORDER BY p.updated_at DESC",
            )
            .bind(owner_id)
            .fetch_all(pool)
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(|r| map_project_row!(r))
            .collect::<Vec<_>>()
        });
        Ok(list)
    }

    pub async fn get_project_for_user(
        &self,
        project_id: &str,
        requester_id: &str,
        is_admin: bool,
    ) -> ArResult<ProjectRecord> {
        let item = on_pool_exec!(self, pool => {
            sqlx::query(
                "SELECT p.id, p.owner_id, p.organization_id, p.name, p.slug, p.description, p.visibility, p.active_version_id, p.created_at, p.updated_at
                 FROM projects p
                 LEFT JOIN organization_members om ON om.organization_id = p.organization_id AND om.user_id = $2
                 WHERE p.id = $1 AND ($3 OR p.owner_id = $2 OR om.user_id IS NOT NULL OR p.visibility = 'public')",
            )
            .bind(project_id)
            .bind(requester_id)
            .bind(is_admin)
            .fetch_optional(pool)
            .await
            .map_err(map_db_err)?
            .map(|r| map_project_row!(r))
        })
        .ok_or_else(|| ArError::NotFound("project not found or access denied".to_string()))?;
        Ok(item)
    }

    pub async fn update_project_for_owner(
        &self,
        project_id: &str,
        owner_id: &str,
        name: Option<&str>,
        description: Option<&str>,
        visibility: Option<&str>,
    ) -> ArResult<ProjectRecord> {
        let existing = self
            .get_project_for_user(project_id, owner_id, false)
            .await?;
        if existing.owner_id != owner_id {
            return Err(ArError::Forbidden(
                "only project owner may edit project".to_string(),
            ));
        }
        let next_name = name.unwrap_or(&existing.name);
        let next_desc = description.unwrap_or(&existing.description);
        let next_vis = visibility.unwrap_or(&existing.visibility);
        let now = Utc::now();

        on_pool_exec!(self, pool => {
            sqlx::query(
                "UPDATE projects SET name = $1, description = $2, visibility = $3, updated_at = $4
                 WHERE id = $5 AND owner_id = $6",
            )
            .bind(next_name)
            .bind(next_desc)
            .bind(next_vis)
            .bind(now)
            .bind(project_id)
            .bind(owner_id)
            .execute(pool)
            .await
            .map_err(map_db_err)?;
        });

        self.get_project_for_user(project_id, owner_id, false).await
    }

    pub async fn delete_project_for_owner(&self, project_id: &str, owner_id: &str) -> ArResult<()> {
        let affected = on_pool_exec!(self, pool => {
            sqlx::query("DELETE FROM projects WHERE id = $1 AND owner_id = $2")
                .bind(project_id)
                .bind(owner_id)
                .execute(pool)
                .await
                .map_err(map_db_err)?
                .rows_affected()
        });
        if affected == 0 {
            return Err(ArError::NotFound(
                "project not found or access denied".to_string(),
            ));
        }
        Ok(())
    }

    pub async fn create_organization(
        &self,
        owner_id: &str,
        name: &str,
        slug: &str,
    ) -> ArResult<String> {
        let org_id = Uuid::now_v7().to_string();
        let now = Utc::now();
        on_pool_exec!(self, pool => {
            let mut tx = pool.begin().await.map_err(map_db_err)?;
            sqlx::query(
                "INSERT INTO organizations (id, name, slug, owner_id, plan_tier, created_at)
                 VALUES ($1, $2, $3, $4, 'standard', $5)",
            )
            .bind(&org_id)
            .bind(name)
            .bind(slug)
            .bind(owner_id)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(map_db_err)?;

            sqlx::query(
                "INSERT INTO organization_members (organization_id, user_id, member_role, invited_by, joined_at)
                 VALUES ($1, $2, 'owner', $2, $3)",
            )
            .bind(&org_id)
            .bind(owner_id)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(map_db_err)?;
            tx.commit().await.map_err(map_db_err)?;
        });
        Ok(org_id)
    }

    pub async fn share_project_with_member(
        &self,
        project_id: &str,
        owner_id: &str,
        member_email: &str,
        visibility: &str,
    ) -> ArResult<()> {
        let project = self
            .get_project_for_user(project_id, owner_id, false)
            .await?;
        if project.owner_id != owner_id {
            return Err(ArError::Forbidden(
                "only owner can share project".to_string(),
            ));
        }
        let org_id = match project.organization_id {
            Some(id) => id,
            None => {
                let id = self
                    .create_organization(
                        owner_id,
                        &format!("{} Team", project.name),
                        &format!("team-{}", &project_id[..8]),
                    )
                    .await?;
                on_pool_exec!(self, pool => {
                    sqlx::query("UPDATE projects SET organization_id = $1, visibility = $2 WHERE id = $3")
                        .bind(&id)
                        .bind(visibility)
                        .bind(project_id)
                        .execute(pool)
                        .await
                        .map_err(map_db_err)?;
                });
                id
            }
        };

        if let Some(member) = self.find_user_by_email(member_email).await? {
            let now = Utc::now();
            on_pool_exec!(self, pool => {
                sqlx::query(
                    "INSERT INTO organization_members (organization_id, user_id, member_role, invited_by, joined_at)
                     VALUES ($1, $2, 'editor', $3, $4) ON CONFLICT (organization_id, user_id) DO NOTHING",
                )
                .bind(&org_id)
                .bind(&member.id)
                .bind(owner_id)
                .bind(now)
                .execute(pool)
                .await
                .map_err(map_db_err)?;
            });
        } else {
            return Err(ArError::NotFound(
                "collaborator email not found".to_string(),
            ));
        }
        Ok(())
    }
}
