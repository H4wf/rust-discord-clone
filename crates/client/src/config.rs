//! Desktop client configuration: the HTTP and WebSocket endpoints of the server.
//!
//! The user enters a base URL such as `http://127.0.0.1:3000`. The client
//! derives the WebSocket endpoint (`ws://127.0.0.1:3000/ws`) so the same value
//! works for both transports; a `ws://`/`wss://` URL is accepted too and the
//! HTTP origin is derived from it.

/// Default local server URL used by the desktop client.
pub const DEFAULT_SERVER_URL: &str = "http://127.0.0.1:3000";

/// Default maximum message length, matching the server's default. The server
/// remains the authority; this only stops the UI from sending absurd input.
pub const DEFAULT_MAX_MESSAGE_LENGTH: usize = 2_000;

/// Endpoints and limits for one client session.
#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// HTTP base URL, without a trailing slash, e.g. `http://127.0.0.1:3000`.
    pub server_url: String,
    /// WebSocket URL, including the `/ws` path.
    pub ws_url: String,
    /// Maximum accepted message length in characters.
    pub max_message_length: usize,
}

impl ClientConfig {
    /// Build a configuration from a user-supplied URL.
    ///
    /// Accepts `http://`, `https://`, `ws://` and `wss://` URLs. A missing
    /// scheme or an empty host is reported as an error so the auth screen can
    /// show a useful message instead of failing silently later.
    pub fn new(server_url: &str) -> Result<Self, String> {
        let (http_url, ws_url) = split_endpoints(server_url)?;
        let max_message_length = std::env::var("MAX_MESSAGE_LENGTH")
            .ok()
            .and_then(|raw| raw.parse::<usize>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(DEFAULT_MAX_MESSAGE_LENGTH);

        Ok(Self {
            server_url: http_url,
            ws_url,
            max_message_length,
        })
    }

    /// Load configuration from the environment, falling back to a local server.
    pub fn from_env() -> Self {
        let raw =
            std::env::var("DISCORD_SERVER_URL").unwrap_or_else(|_| DEFAULT_SERVER_URL.to_string());

        Self::new(&raw).unwrap_or_else(|_| Self {
            server_url: DEFAULT_SERVER_URL.to_string(),
            ws_url: "ws://127.0.0.1:3000/ws".to_string(),
            max_message_length: DEFAULT_MAX_MESSAGE_LENGTH,
        })
    }

    /// The default configuration, used when the environment holds no URL.
    pub fn local() -> Self {
        Self::new(DEFAULT_SERVER_URL).expect("the default server URL is valid")
    }
}

/// Split a user-supplied URL into its HTTP and WebSocket forms.
fn split_endpoints(input: &str) -> Result<(String, String), String> {
    let trimmed = input.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("Enter a server URL such as http://127.0.0.1:3000".to_string());
    }

    let (scheme, rest) = trimmed.split_once("://").ok_or_else(|| {
        "Include a scheme in the server URL, e.g. http://127.0.0.1:3000".to_string()
    })?;

    if rest.is_empty() {
        return Err("The server URL is missing a host.".to_string());
    }

    let (host, path) = match rest.split_once('/') {
        Some((host, path)) => (host, format!("/{path}")),
        None => (rest, String::new()),
    };

    if host.is_empty() || host.contains('/') {
        return Err("The server URL has an invalid host.".to_string());
    }

    let ws_path = if path.is_empty() || path == "/" || path == "/ws" {
        "/ws".to_string()
    } else {
        path.trim_end_matches('/').to_string()
    };

    match scheme {
        "http" | "https" => {
            let ws_scheme = if scheme == "https" { "wss" } else { "ws" };
            Ok((
                format!("{scheme}://{host}"),
                format!("{ws_scheme}://{host}{ws_path}"),
            ))
        }
        "ws" | "wss" => {
            let http_scheme = if scheme == "wss" { "https" } else { "http" };
            Ok((
                format!("{http_scheme}://{host}"),
                format!("{scheme}://{host}{ws_path}"),
            ))
        }
        other => Err(format!(
            "Unsupported scheme {other:?}; use http, https, ws or wss."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_url_gets_default_websocket_path() {
        let config = ClientConfig::new("http://127.0.0.1:3000").expect("valid URL");
        assert_eq!(config.server_url, "http://127.0.0.1:3000");
        assert_eq!(config.ws_url, "ws://127.0.0.1:3000/ws");
    }

    #[test]
    fn websocket_url_gets_http_origin() {
        let config = ClientConfig::new("wss://example.com/ws").expect("valid URL");
        assert_eq!(config.server_url, "https://example.com");
        assert_eq!(config.ws_url, "wss://example.com/ws");
    }

    #[test]
    fn trailing_slash_is_normalized() {
        let config = ClientConfig::new("http://localhost:8080/").expect("valid URL");
        assert_eq!(config.server_url, "http://localhost:8080");
        assert_eq!(config.ws_url, "ws://localhost:8080/ws");
    }

    #[test]
    fn custom_ws_path_is_preserved() {
        let config = ClientConfig::new("ws://example.com/socket").expect("valid URL");
        assert_eq!(config.server_url, "http://example.com");
        assert_eq!(config.ws_url, "ws://example.com/socket");
    }

    #[test]
    fn missing_scheme_is_rejected() {
        assert!(ClientConfig::new("127.0.0.1:3000").is_err());
    }
}
