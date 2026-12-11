//! Authentication endpoints: register, login and the current user.
//!
//! Both `register` and `login` return a bearer token plus the public user
//! representation. `me` returns the user for an existing token.

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use discord_shared::models::User;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::auth::{create_token, hash_password, verify_password, AuthUser};
use crate::db;
use crate::error::{is_unique_violation, AppError};
use crate::state::AppState;
use crate::validation::{
    normalize_email, validate_display_name, validate_password, validate_username,
};

/// Routes for the authentication endpoints.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/auth/register", post(register))
        .route("/api/auth/login", post(login))
        .route("/api/auth/me", get(me))
}

/// Body of `POST /api/auth/register`.
#[derive(Debug, Deserialize)]
pub struct RegisterRequest {
    pub username: String,
    pub email: String,
    pub password: String,
    /// Optional display name; defaults to the username.
    #[serde(default)]
    pub display_name: Option<String>,
}

/// Body of `POST /api/auth/login`.
///
/// `identifier` accepts either an email address or a username. The `email` and
/// `username` field names are accepted as aliases for clients that prefer them.
#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    #[serde(alias = "email", alias = "username")]
    pub identifier: String,
    pub password: String,
}

/// Response returned by register and login.
#[derive(Debug, Serialize)]
pub struct AuthResponse {
    /// Signed bearer token.
    pub token: String,
    /// Scheme of the token; always `Bearer`.
    pub token_type: &'static str,
    /// Token lifetime in seconds.
    pub expires_in: u64,
    /// The authenticated account.
    pub user: User,
}

async fn register(
    State(state): State<AppState>,
    Json(payload): Json<RegisterRequest>,
) -> Result<(StatusCode, Json<AuthResponse>), AppError> {
    let username = validate_username(&payload.username)?;
    let email = normalize_email(&payload.email)?;
    validate_password(&payload.password)?;
    let display_name = validate_display_name(payload.display_name, &username)?;

    let user = User::new(Uuid::new_v4(), username, display_name, email);
    let password_hash = hash_password(&payload.password)?;

    db::create_user(&state.pool, &user, &password_hash)
        .await
        .map_err(|err| {
            if is_unique_violation(&err) {
                AppError::Conflict("username or email is already registered".to_string())
            } else {
                err
            }
        })?;

    let token = create_token(&user, &state.config.jwt_secret, state.config.jwt_ttl_secs)?;

    Ok((
        StatusCode::CREATED,
        Json(AuthResponse {
            token,
            token_type: "Bearer",
            expires_in: state.config.jwt_ttl_secs,
            user,
        }),
    ))
}

async fn login(
    State(state): State<AppState>,
    Json(payload): Json<LoginRequest>,
) -> Result<Json<AuthResponse>, AppError> {
    let identifier = payload.identifier.trim();
    if identifier.is_empty() || payload.password.is_empty() {
        // Same response for unknown users and wrong passwords: do not reveal
        // which accounts exist.
        return Err(AppError::Unauthorized);
    }

    let credentials = if identifier.contains('@') {
        db::get_user_by_email_with_password(&state.pool, &identifier.to_lowercase()).await?
    } else {
        db::get_user_by_username_with_password(&state.pool, identifier).await?
    };

    let Some(credentials) = credentials else {
        return Err(AppError::Unauthorized);
    };

    if !verify_password(&payload.password, &credentials.password_hash)? {
        return Err(AppError::Unauthorized);
    }

    let token = create_token(
        &credentials.user,
        &state.config.jwt_secret,
        state.config.jwt_ttl_secs,
    )?;

    Ok(Json(AuthResponse {
        token,
        token_type: "Bearer",
        expires_in: state.config.jwt_ttl_secs,
        user: credentials.user,
    }))
}

async fn me(AuthUser { user, .. }: AuthUser) -> Json<User> {
    Json(user)
}
