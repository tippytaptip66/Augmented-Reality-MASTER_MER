use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RoleName {
    Admin,
    Creator,
    Viewer,
    ApiService,
}

impl RoleName {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Creator => "creator",
            Self::Viewer => "viewer",
            Self::ApiService => "api_service",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "admin" => Self::Admin,
            "creator" => Self::Creator,
            "api_service" => Self::ApiService,
            _ => Self::Viewer,
        }
    }

    pub fn permissions(&self) -> HashSet<Permission> {
        use Permission::*;
        match self {
            Self::Admin => [
                ProjectsRead,
                ProjectsWrite,
                AssetsRead,
                AssetsWrite,
                ExperiencesRead,
                ExperiencesWrite,
                ExperiencesPublish,
                JobsCreate,
                JobsRead,
                AnalyticsRead,
                ApiKeysManage,
                AdminAuditRead,
                AdminUsersManage,
            ]
            .into_iter()
            .collect(),
            Self::Creator => [
                ProjectsRead,
                ProjectsWrite,
                AssetsRead,
                AssetsWrite,
                ExperiencesRead,
                ExperiencesWrite,
                ExperiencesPublish,
                JobsCreate,
                JobsRead,
                AnalyticsRead,
                ApiKeysManage,
            ]
            .into_iter()
            .collect(),
            Self::ApiService => [
                ProjectsRead,
                AssetsRead,
                AssetsWrite,
                ExperiencesRead,
                ExperiencesWrite,
                JobsCreate,
                JobsRead,
                AnalyticsRead,
            ]
            .into_iter()
            .collect(),
            Self::Viewer => [
                ProjectsRead,
                AssetsRead,
                ExperiencesRead,
                JobsRead,
                AnalyticsRead,
            ]
            .into_iter()
            .collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    ProjectsRead,
    ProjectsWrite,
    AssetsRead,
    AssetsWrite,
    ExperiencesRead,
    ExperiencesWrite,
    ExperiencesPublish,
    JobsCreate,
    JobsRead,
    AnalyticsRead,
    ApiKeysManage,
    AdminAuditRead,
    AdminUsersManage,
}

impl Permission {
    pub fn code(&self) -> &'static str {
        match self {
            Self::ProjectsRead => "projects:read",
            Self::ProjectsWrite => "projects:write",
            Self::AssetsRead => "assets:read",
            Self::AssetsWrite => "assets:write",
            Self::ExperiencesRead => "experiences:read",
            Self::ExperiencesWrite => "experiences:write",
            Self::ExperiencesPublish => "experiences:publish",
            Self::JobsCreate => "jobs:create",
            Self::JobsRead => "jobs:read",
            Self::AnalyticsRead => "analytics:read",
            Self::ApiKeysManage => "api_keys:manage",
            Self::AdminAuditRead => "admin:audit:read",
            Self::AdminUsersManage => "admin:users:manage",
        }
    }
}
