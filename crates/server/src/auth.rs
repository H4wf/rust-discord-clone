//! Password hashing, JWT issuance/verification and the authenticated extractor.
//!
//! Passwords are hashed with Argon2id (salted, memory-hard) and verified with
//! the same library. Tokens are HS256 JWTs signed with `JWT_SECRET` and carry
//! the user id, username, issuer and audience plus an expiry.

use argon2::password_hash::{
    rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString,
};
use argon2::Argon2;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use chrono::Utc;
use discord_shared::models::User;
use jsonwebtoken::{decode, encode, Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db;
use crate::error::{AppError, AppResult};
use crate::state::ServerState;

/// JWT issuer, recorded in the `iss` claim.
const ISSUER: &str = "discord-clone";
/// JWT audience, recorded in the `aud` claim.
const AUDIENCE: &str = "discord-clone-client";

/// Claims embedded in every access token.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    /// Subject: the user id as a UUID string.
    pub sub: String,
    /// Username at the time the token was issued.
    pub username: String,
    /// Issued-at timestamp (seconds).
    pub iat: usize,
    /// Expiry timestamp (seconds).
    pub exp: usize,
    /// Issuer.
    pub iss: String,
    /// Audience.
    pub aud: String,
}

impl Claims {
    /// Build claims for `user` that expire after `ttl_secs` seconds.
    pub fn new(user: &User, ttl_secs: u64) -> Self {
        let now = Utc::now().timestamp();
        Self {
            sub: user.id.to_string(),
            username: user.username.clone(),
            iat: now as usize,
            exp: (now + ttl_secs as i64) as usize,
            iss: ISSUER.to_string(),
            aud: AUDIENCE.to_string(),
        }
    }
}

/// Hash a password with a fresh random salt using Argon2id.
pub fn hash_password(password: &str) -> AppResult<String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| AppError::Internal)
}

/// Verify a password against a PHC-encoded hash.
///
/// Returns `Ok(false)` for a wrong password and `Ok(true)` for a correct one;
/// a malformed hash is reported as [`AppError::Internal`].
pub fn verify_password(password: &str, hash: &str) -> AppResult<bool> {
    let parsed = PasswordHash::new(hash).map_err(|_| AppError::Internal)?;

    Ok(Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok())
}

/// Create a signed HS256 JWT for `user`.
pub fn create_token(user: &User, secret: &str, ttl_secs: u64) -> AppResult<String> {
    let claims = Claims::new(user, ttl_secs);
    encode_token(&claims, secret)
}

/// Sign pre-built claims. Used by [`create_token`] and by tests that need a
/// token with a specific expiry.
pub fn encode_token(claims: &Claims, secret: &str) -> AppResult<String> {
    encode(
        &Header::default(),
        claims,
        &EncodingKey::from_secret(secret.as_bytes()),
    )
    .map_err(|_| AppError::Internal)
}

/// Verify a JWT signature, expiry, issuer and audience.
///
/// Any failure (malformed token, bad signature, expired, wrong issuer/audience)
/// is reported as [`AppError::Unauthorized`].
pub fn validate_token(token: &str, secret: &str) -> AppResult<Claims> {
    let mut validation = Validation::new(Algorithm::HS256);
    validation.set_issuer(&[ISSUER]);
    validation.set_audience(&[AUDIENCE]);
    validation.validate_exp = true;

    let data = decode::<Claims>(
        token,
        &DecodingKey::from_secret(secret.as_bytes()),
        &validation,
    )
    .map_err(|_| AppError::Unauthorized)?;

    Ok(data.claims)
}

/// Authenticated caller, extracted from the `Authorization: Bearer <token>`
/// header.
///
/// The token is verified and the user is reloaded from the database, so a token
/// for a deleted user is rejected instead of authorizing a stale identity.
pub struct AuthUser {
    /// The authenticated user.
    pub user: User,
    /// The raw bearer token (useful for auditing/logging).
    pub token: String,
}

impl<S> FromRequestParts<S> for AuthUser
where
    S: Send + Sync + ServerState,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let header = parts
            .headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .ok_or(AppError::Unauthorized)?;

        let token = header
            .strip_prefix("Bearer ")
            .ok_or(AppError::Unauthorized)?
            .trim();

        if token.is_empty() {
            return Err(AppError::Unauthorized);
        }

        let claims = validate_token(token, state.jwt_secret())?;
        let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;
        let user = db::get_user_by_id(state.pool(), user_id)
            .await?
            .ok_or(AppError::Unauthorized)?;

        Ok(Self {
            user,
            token: token.to_string(),
        })
    }
}
