use ar_core::{ArError, ArResult, Permission, RoleName, UserSummary, sha256_hex};
use ar_database::Database;
use argon2::{
    Algorithm, Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier, Version,
    password_hash::{SaltString, rand_core::OsRng},
};
use chrono::Utc;
use jsonwebtoken::{DecodingKey, EncodingKey, Header, Validation, decode, encode};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessTokenClaims {
    pub sub: String,
    pub email: String,
    pub roles: Vec<String>,
    pub exp: usize,
    pub iat: usize,
    pub jti: String,
}

#[derive(Debug, Clone)]
pub struct AuthenticatedPrincipal {
    pub user_id: String,
    pub roles: Vec<RoleName>,
    pub via_api_key: bool,
}

impl AuthenticatedPrincipal {
    pub fn is_admin(&self) -> bool {
        self.roles.contains(&RoleName::Admin)
    }

    pub fn has_permission(&self, perm: Permission) -> bool {
        self.roles.iter().any(|r| r.permissions().contains(&perm))
    }

    pub fn require_permission(&self, perm: Permission) -> ArResult<()> {
        if self.has_permission(perm) {
            Ok(())
        } else {
            Err(ArError::Forbidden(format!(
                "missing required permission: {}",
                perm.code()
            )))
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthTokens {
    pub access_token: String,
    pub refresh_token: String,
    pub csrf_token: String,
    pub expires_in_secs: i64,
    pub user: UserSummary,
}

#[derive(Clone)]
pub struct AuthService {
    db: Database,
    jwt_secret: String,
    access_ttl_secs: i64,
    refresh_ttl_secs: i64,
}

impl AuthService {
    pub fn new(
        db: Database,
        jwt_secret: String,
        access_ttl_secs: i64,
        refresh_ttl_secs: i64,
    ) -> Self {
        Self {
            db,
            jwt_secret,
            access_ttl_secs,
            refresh_ttl_secs,
        }
    }

    pub fn hash_password(password: &str) -> ArResult<String> {
        if password.len() < 8 {
            return Err(ArError::Validation(
                "password must be at least 8 characters".to_string(),
            ));
        }
        let salt = SaltString::generate(&mut OsRng);
        let params = Params::new(19_456, 2, 1, None)
            .map_err(|e| ArError::Internal(format!("argon2 params failed: {e}")))?;
        let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
        let hash = argon2
            .hash_password(password.as_bytes(), &salt)
            .map_err(|e| ArError::Internal(format!("password hashing failed: {e}")))?;
        Ok(hash.to_string())
    }

    pub fn verify_password(password: &str, hash: &str) -> ArResult<bool> {
        let parsed = PasswordHash::new(hash)
            .map_err(|e| ArError::Internal(format!("invalid password hash: {e}")))?;
        Ok(Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok())
    }

    pub async fn register(
        &self,
        email: &str,
        username: &str,
        password: &str,
        display_name: &str,
        user_agent: Option<&str>,
        ip_hash: Option<&str>,
    ) -> ArResult<AuthTokens> {
        let email = email.trim().to_lowercase();
        if !email.contains('@') || username.trim().len() < 3 {
            return Err(ArError::Validation(
                "valid email and username (>=3 chars) required".to_string(),
            ));
        }
        let pw_hash = Self::hash_password(password)?;
        let user = self
            .db
            .create_user(
                &email,
                username.trim(),
                &pw_hash,
                display_name.trim(),
                RoleName::Creator,
            )
            .await?;

        let family_id = Uuid::now_v7().to_string();
        self.issue_tokens_for_user(user, &family_id, user_agent, ip_hash)
            .await
    }

    pub async fn login(
        &self,
        email: &str,
        password: &str,
        user_agent: Option<&str>,
        ip_hash: Option<&str>,
    ) -> ArResult<AuthTokens> {
        let email = email.trim().to_lowercase();
        let row = self
            .db
            .find_user_by_email(&email)
            .await?
            .ok_or_else(|| ArError::Unauthorized("invalid email or password".to_string()))?;
        if !row.is_active || !Self::verify_password(password, &row.password_hash)? {
            return Err(ArError::Unauthorized(
                "invalid email or password".to_string(),
            ));
        }
        let user = self.db.get_user_summary(&row.id).await?;
        let family_id = Uuid::now_v7().to_string();
        self.issue_tokens_for_user(user, &family_id, user_agent, ip_hash)
            .await
    }

    /// Rotate refresh token. Reuse of an already-revoked refresh token revokes the entire token family.
    pub async fn refresh(
        &self,
        refresh_token: &str,
        user_agent: Option<&str>,
        ip_hash: Option<&str>,
    ) -> ArResult<AuthTokens> {
        let hash = sha256_hex(refresh_token.as_bytes());
        let session = self
            .db
            .find_session_by_refresh_hash(&hash)
            .await?
            .ok_or_else(|| ArError::Unauthorized("invalid refresh token".to_string()))?;

        if session.revoked_at.is_some() {
            // Possible refresh token theft detected: revoke all sessions in family.
            let _ = self.db.revoke_token_family(&session.token_family_id).await;
            return Err(ArError::Unauthorized(
                "refresh token reuse detected; session family revoked".to_string(),
            ));
        }
        if session.expires_at < Utc::now() {
            return Err(ArError::Unauthorized("refresh token expired".to_string()));
        }
        self.db.revoke_session(&session.id).await?;
        let user = self.db.get_user_summary(&session.user_id).await?;
        self.issue_tokens_for_user(user, &session.token_family_id, user_agent, ip_hash)
            .await
    }

    pub async fn logout(&self, refresh_token: &str) -> ArResult<()> {
        let hash = sha256_hex(refresh_token.as_bytes());
        if let Some(session) = self.db.find_session_by_refresh_hash(&hash).await? {
            self.db
                .revoke_token_family(&session.token_family_id)
                .await?;
        }
        Ok(())
    }

    async fn issue_tokens_for_user(
        &self,
        user: UserSummary,
        family_id: &str,
        user_agent: Option<&str>,
        ip_hash: Option<&str>,
    ) -> ArResult<AuthTokens> {
        let now = Utc::now().timestamp();
        let exp = (now + self.access_ttl_secs) as usize;
        let claims = AccessTokenClaims {
            sub: user.id.clone(),
            email: user.email.clone(),
            roles: user.roles.clone(),
            exp,
            iat: now as usize,
            jti: Uuid::now_v7().to_string(),
        };
        let key = EncodingKey::from_secret(self.jwt_secret.as_bytes())
            .map_err(|e| ArError::Internal(format!("jwt key failed: {e}")))?;
        let access_token = encode(&Header::default(), &claims, &key)
            .map_err(|e| ArError::Internal(format!("jwt encode failed: {e}")))?;

        let refresh_token = random_token_hex(32);
        let csrf_token = random_token_hex(24);
        let refresh_hash = sha256_hex(refresh_token.as_bytes());
        let csrf_hash = sha256_hex(csrf_token.as_bytes());
        let expires_at = Utc::now() + chrono::Duration::seconds(self.refresh_ttl_secs);

        self.db
            .create_session(
                &user.id,
                &refresh_hash,
                family_id,
                &csrf_hash,
                user_agent,
                ip_hash,
                expires_at,
            )
            .await?;

        Ok(AuthTokens {
            access_token,
            refresh_token,
            csrf_token,
            expires_in_secs: self.access_ttl_secs,
            user,
        })
    }

    pub fn verify_access_jwt(&self, token: &str) -> ArResult<AuthenticatedPrincipal> {
        let key = DecodingKey::from_secret(self.jwt_secret.as_bytes())
            .map_err(|e| ArError::Internal(format!("jwt key failed: {e}")))?;
        let data = decode::<AccessTokenClaims>(token, &key, &Validation::default())
            .map_err(|e| ArError::Unauthorized(format!("invalid JWT: {e}")))?;
        let roles = data
            .claims
            .roles
            .iter()
            .map(|r| RoleName::from_str_lossy(r))
            .collect();
        Ok(AuthenticatedPrincipal {
            user_id: data.claims.sub,
            roles,
            via_api_key: false,
        })
    }

    pub async fn authenticate_header(
        &self,
        auth_header: Option<&str>,
        api_key_header: Option<&str>,
    ) -> ArResult<AuthenticatedPrincipal> {
        if let Some(key) = api_key_header {
            return self.verify_api_key(key.trim()).await;
        }
        let header = auth_header.ok_or_else(|| {
            ArError::Unauthorized("missing authorization credentials".to_string())
        })?;
        let token = header
            .strip_prefix("Bearer ")
            .or_else(|| header.strip_prefix("bearer "))
            .ok_or_else(|| ArError::Unauthorized("expected Bearer token".to_string()))?
            .trim();
        if token.starts_with("ark_") {
            self.verify_api_key(token).await
        } else {
            self.verify_access_jwt(token)
        }
    }

    pub async fn generate_api_key(
        &self,
        owner_id: &str,
        name: &str,
        scopes: &[String],
    ) -> ArResult<(String, ar_database::users::ApiKeyRow)> {
        let prefix = random_token_hex(4);
        let secret = random_token_hex(24);
        let plaintext = format!("ark_{prefix}_{secret}");
        let key_hash = sha256_hex(plaintext.as_bytes());
        let row = self
            .db
            .create_api_key(owner_id, name, &prefix, &key_hash, scopes, None)
            .await?;
        Ok((plaintext, row))
    }

    pub async fn verify_api_key(&self, plaintext: &str) -> ArResult<AuthenticatedPrincipal> {
        let key_hash = sha256_hex(plaintext.as_bytes());
        let row = self
            .db
            .authenticate_api_key(&key_hash)
            .await?
            .ok_or_else(|| ArError::Unauthorized("invalid or revoked API key".to_string()))?;
        let db_roles = self.db.get_user_roles(&row.owner_id).await?;
        let roles = if db_roles.is_empty() {
            vec![RoleName::ApiService]
        } else {
            db_roles
                .into_iter()
                .map(|r| RoleName::from_str_lossy(&r))
                .collect()
        };
        Ok(AuthenticatedPrincipal {
            user_id: row.owner_id,
            roles,
            via_api_key: true,
        })
    }

    /// Constant-time CSRF check comparing raw header token against stored SHA-256 hex digest.
    pub fn verify_csrf_token(raw_token: &str, expected_hash_hex: &str) -> bool {
        let computed = sha256_hex(raw_token.as_bytes());
        computed
            .as_bytes()
            .ct_eq(expected_hash_hex.as_bytes())
            .into()
    }
}

pub fn random_token_hex(byte_len: usize) -> String {
    let mut buf = vec![0_u8; byte_len];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    hex::encode(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn password_jwt_and_refresh_rotation_detects_reuse() {
        let db = Database::connect("sqlite::memory:", 1).await.unwrap();
        db.migrate().await.unwrap();
        let auth = AuthService::new(
            db,
            "test-secret-key-at-least-32-chars-long".into(),
            900,
            3600,
        );

        let reg = auth
            .register(
                "alice@example.com",
                "alice",
                "StrongPass123!",
                "Alice",
                None,
                None,
            )
            .await
            .unwrap();
        let principal = auth.verify_access_jwt(&reg.access_token).unwrap();
        assert_eq!(principal.user_id, reg.user.id);
        assert!(principal.has_permission(Permission::ProjectsWrite));

        let rotated = auth.refresh(&reg.refresh_token, None, None).await.unwrap();
        assert_ne!(rotated.refresh_token, reg.refresh_token);

        // Reusing old token must fail AND revoke the rotated token's family!
        assert!(auth.refresh(&reg.refresh_token, None, None).await.is_err());
        assert!(
            auth.refresh(&rotated.refresh_token, None, None)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn api_key_auth_and_revocation() {
        let db = Database::connect("sqlite::memory:", 1).await.unwrap();
        db.migrate().await.unwrap();
        let auth = AuthService::new(
            db.clone(),
            "test-secret-key-at-least-32-chars-long".into(),
            900,
            3600,
        );
        let reg = auth
            .register(
                "bob@example.com",
                "bob",
                "StrongPass123!",
                "Bob",
                None,
                None,
            )
            .await
            .unwrap();
        let (key, row) = auth
            .generate_api_key(&reg.user.id, "cli-key", &["write".into()])
            .await
            .unwrap();
        let p = auth.verify_api_key(&key).await.unwrap();
        assert_eq!(p.user_id, reg.user.id);
        assert!(p.via_api_key);

        db.revoke_api_key(&row.id, &reg.user.id).await.unwrap();
        assert!(auth.verify_api_key(&key).await.is_err());
    }
}
