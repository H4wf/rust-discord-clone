//! Input validation shared by the auth and guild/channel handlers.
//!
//! Validation is deliberately small and permissive about characters (but strict
//! about length and whitespace) so clients are not rejected for cosmetic
//! differences, while empty or absurd payloads are rejected before touching
//! the database.

use crate::error::{AppError, AppResult};

/// Maximum username length in characters.
pub const MAX_USERNAME_LEN: usize = 32;
/// Maximum email length in characters.
pub const MAX_EMAIL_LEN: usize = 254;
/// Maximum display name length in characters.
pub const MAX_DISPLAY_NAME_LEN: usize = 64;
/// Maximum guild name length in characters.
pub const MAX_GUILD_NAME_LEN: usize = 100;
/// Maximum channel name length in characters.
pub const MAX_CHANNEL_NAME_LEN: usize = 100;
/// Minimum password length in characters.
pub const MIN_PASSWORD_LEN: usize = 8;
/// Maximum password length in characters.
pub const MAX_PASSWORD_LEN: usize = 128;

/// Validate and trim a username. Usernames may not contain `@` (that would be
/// ambiguous with the login identifier), whitespace or control characters.
pub fn validate_username(raw: &str) -> AppResult<String> {
    let username = raw.trim();

    if username.is_empty() {
        return Err(AppError::BadRequest(
            "username must not be empty".to_string(),
        ));
    }
    if username.chars().count() > MAX_USERNAME_LEN {
        return Err(AppError::BadRequest(format!(
            "username must be at most {MAX_USERNAME_LEN} characters"
        )));
    }
    if username.contains('@') {
        return Err(AppError::BadRequest(
            "username must not contain '@'".to_string(),
        ));
    }
    if username
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(AppError::BadRequest(
            "username must not contain whitespace or control characters".to_string(),
        ));
    }

    Ok(username.to_string())
}

/// Validate and normalize an email address (trimmed, lowercased).
pub fn normalize_email(raw: &str) -> AppResult<String> {
    let email = raw.trim().to_lowercase();

    if email.is_empty() {
        return Err(AppError::BadRequest("email must not be empty".to_string()));
    }
    if email.chars().count() > MAX_EMAIL_LEN {
        return Err(AppError::BadRequest(format!(
            "email must be at most {MAX_EMAIL_LEN} characters"
        )));
    }
    if email
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(AppError::BadRequest(
            "email must not contain whitespace or control characters".to_string(),
        ));
    }

    let (local, domain) = email
        .split_once('@')
        .ok_or_else(|| AppError::BadRequest("email must contain '@'".to_string()))?;

    if local.is_empty() || domain.is_empty() {
        return Err(AppError::BadRequest(
            "email must have a local part and a domain".to_string(),
        ));
    }

    Ok(email)
}

/// Validate an optional display name, falling back to the username when absent
/// or blank.
pub fn validate_display_name(raw: Option<String>, fallback: &str) -> AppResult<String> {
    let Some(raw) = raw else {
        return Ok(fallback.to_string());
    };

    let display_name = raw.trim();
    if display_name.is_empty() {
        return Ok(fallback.to_string());
    }
    if display_name.chars().count() > MAX_DISPLAY_NAME_LEN {
        return Err(AppError::BadRequest(format!(
            "display name must be at most {MAX_DISPLAY_NAME_LEN} characters"
        )));
    }
    if display_name.chars().any(|ch| ch.is_control()) {
        return Err(AppError::BadRequest(
            "display name must not contain control characters".to_string(),
        ));
    }

    Ok(display_name.to_string())
}

/// Validate a new password's length. Login does not call this: existing users
/// may have older credentials and only verification matters there.
pub fn validate_password(raw: &str) -> AppResult<()> {
    let length = raw.chars().count();

    if length < MIN_PASSWORD_LEN {
        return Err(AppError::BadRequest(format!(
            "password must be at least {MIN_PASSWORD_LEN} characters"
        )));
    }
    if length > MAX_PASSWORD_LEN {
        return Err(AppError::BadRequest(format!(
            "password must be at most {MAX_PASSWORD_LEN} characters"
        )));
    }

    Ok(())
}

/// Validate and trim a guild name.
pub fn validate_guild_name(raw: &str) -> AppResult<String> {
    let name = raw.trim();

    if name.is_empty() {
        return Err(AppError::BadRequest(
            "guild name must not be empty".to_string(),
        ));
    }
    if name.chars().count() > MAX_GUILD_NAME_LEN {
        return Err(AppError::BadRequest(format!(
            "guild name must be at most {MAX_GUILD_NAME_LEN} characters"
        )));
    }
    if name.chars().any(|ch| ch.is_control()) {
        return Err(AppError::BadRequest(
            "guild name must not contain control characters".to_string(),
        ));
    }

    Ok(name.to_string())
}

/// Validate and trim a channel name. Discord channel names are lowercase-free
/// but cannot contain whitespace or control characters.
pub fn validate_channel_name(raw: &str) -> AppResult<String> {
    let name = raw.trim();

    if name.is_empty() {
        return Err(AppError::BadRequest(
            "channel name must not be empty".to_string(),
        ));
    }
    if name.chars().count() > MAX_CHANNEL_NAME_LEN {
        return Err(AppError::BadRequest(format!(
            "channel name must be at most {MAX_CHANNEL_NAME_LEN} characters"
        )));
    }
    if name.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return Err(AppError::BadRequest(
            "channel name must not contain whitespace or control characters".to_string(),
        ));
    }

    Ok(name.to_string())
}
