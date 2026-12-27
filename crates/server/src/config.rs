//! Runtime configuration parsing for `refit server` and `refit agent`.

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;

use refit_protocol::AuthMode;

/// Configuration for `refit server` mode.
#[derive(Clone)]
pub struct ServerConfig {
    /// TCP bind address (`host:port`), e.g. `0.0.0.0:8080`.
    pub addr: String,
    /// Directory storing `refit.db` and `master.key`.
    pub data_dir: PathBuf,
    /// Optional bootstrap password for first-time initialization.
    pub password: Option<String>,
    /// Optional explicit AEAD master key (hex, base64, or passphrase).
    pub master_key: Option<String>,
    /// Whether session cookies include the `Secure` attribute.
    pub secure_cookie: bool,
    /// Active single-owner authentication mode.
    pub auth_mode: AuthMode,
    /// Trusted proxy header name when `auth_mode == AuthMode::ForwardAuth`.
    pub forward_auth_header: Option<String>,
    /// Whether login rate limiting trusts `X-Forwarded-For` / `X-Real-IP` headers.
    /// Defaults to `true` in `ForwardAuth` mode and `false` in `Password` mode;
    /// can be explicitly overridden via `REFIT_TRUST_PROXY_HEADERS`.
    pub trust_proxy_headers: bool,
    /// Optional externally reachable URL for generating Agent `composeSnippet`.
    pub public_url: Option<String>,
}

impl fmt::Debug for ServerConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerConfig")
            .field("addr", &self.addr)
            .field("data_dir", &self.data_dir)
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .field(
                "master_key",
                &self.master_key.as_ref().map(|_| "[REDACTED]"),
            )
            .field("secure_cookie", &self.secure_cookie)
            .field("auth_mode", &self.auth_mode)
            .field("forward_auth_header", &self.forward_auth_header)
            .field("trust_proxy_headers", &self.trust_proxy_headers)
            .field("public_url", &self.public_url)
            .finish()
    }
}

impl ServerConfig {
    /// Build configuration from CLI args and process environment variables.
    pub fn from_env(addr: String, data_dir: PathBuf) -> Self {
        let vars: HashMap<String, String> = std::env::vars().collect();
        Self::from_env_map(addr, data_dir, &vars)
    }

    /// Build configuration from CLI args and an explicit environment map (testable without mutating env).
    pub fn from_env_map(
        addr: String,
        data_dir: PathBuf,
        vars: &HashMap<String, String>,
    ) -> Self {
        let non_empty = |key: &str| -> Option<String> {
            vars.get(key)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };

        // Support both REFIT_PASSWORD and REFIT_ADMIN_PASSWORD (from docker-compose.yml / README).
        let password = non_empty("REFIT_PASSWORD").or_else(|| non_empty("REFIT_ADMIN_PASSWORD"));
        let master_key = non_empty("REFIT_MASTER_KEY");
        let secure_cookie = non_empty("REFIT_SECURE_COOKIE")
            .map(|v| parse_bool(&v))
            .unwrap_or(false);
        let public_url = non_empty("REFIT_PUBLIC_URL");

        // ForwardAuth activation:
        // 1. REFIT_TRUST_FORWARD_AUTH=<Header-Name> explicitly enables ForwardAuth with that header.
        // 2. Otherwise REFIT_AUTH_MODE=forward_auth enables ForwardAuth using
        //    REFIT_FORWARD_AUTH_HEADER (default "Remote-User").
        let trust_forward_auth = non_empty("REFIT_TRUST_FORWARD_AUTH");
        let auth_mode_env = non_empty("REFIT_AUTH_MODE");

        let (auth_mode, forward_auth_header) = if let Some(header) = trust_forward_auth {
            (AuthMode::ForwardAuth, Some(header))
        } else if auth_mode_env
            .as_deref()
            .is_some_and(|m| m.eq_ignore_ascii_case("forward_auth"))
        {
            let header = non_empty("REFIT_FORWARD_AUTH_HEADER")
                .unwrap_or_else(|| "Remote-User".to_string());
            (AuthMode::ForwardAuth, Some(header))
        } else {
            (AuthMode::Password, None)
        };

        let trust_proxy_headers = non_empty("REFIT_TRUST_PROXY_HEADERS")
            .map(|v| parse_bool(&v))
            .unwrap_or(auth_mode == AuthMode::ForwardAuth);

        Self {
            addr,
            data_dir,
            password,
            master_key,
            secure_cookie,
            auth_mode,
            forward_auth_header,
            trust_proxy_headers,
            public_url,
        }
    }

    /// Resolve the WebSocket URL remote agents should connect to.
    pub fn agent_ws_url(&self, request_host: Option<&str>, request_proto: Option<&str>) -> String {
        if let Some(public) = self.public_url.as_deref() {
            return normalize_agent_ws_url(public);
        }

        if let Some(host) = request_host.map(str::trim).filter(|h| !h.is_empty()) {
            let scheme = match request_proto.map(str::trim) {
                Some(p) if p.eq_ignore_ascii_case("https") => "wss",
                Some(p) if p.eq_ignore_ascii_case("wss") => "wss",
                _ if self.secure_cookie => "wss",
                _ => "ws",
            };
            return format!("{scheme}://{host}/api/agent/ws");
        }

        "wss://refit.example.com/api/agent/ws".to_string()
    }

    /// Render a ready-to-paste `docker-compose.yml` snippet for a newly created Agent host.
    pub fn build_agent_compose_snippet(
        &self,
        host_name: &str,
        token: &str,
        request_host: Option<&str>,
        request_proto: Option<&str>,
    ) -> String {
        let ws_url = self.agent_ws_url(request_host, request_proto);
        let safe_comment_name = host_name.replace(['\r', '\n'], " ");
        format!(
            concat!(
                "# Refit Agent ({name})\n",
                "services:\n",
                "  refit-agent:\n",
                "    image: ghcr.io/xxllllll/refit:latest\n",
                "    container_name: refit-agent\n",
                "    restart: unless-stopped\n",
                "    command: [\"agent\"]\n",
                "    environment:\n",
                "      REFIT_SERVER_URL: \"{ws_url}\"\n",
                "      REFIT_AGENT_TOKEN: \"{token}\"\n",
                "    volumes:\n",
                "      - /var/run/docker.sock:/var/run/docker.sock\n",
            ),
            name = safe_comment_name,
            ws_url = ws_url,
            token = token,
        )
    }
}

/// Configuration for `refit agent` mode.
#[derive(Clone)]
pub struct AgentConfig {
    /// Server WebSocket endpoint (e.g. `wss://refit.example.com/api/agent/ws`).
    pub server_url: String,
    /// Host-specific bearer token issued by Refit server.
    pub token: String,
}

impl fmt::Debug for AgentConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentConfig")
            .field("server_url", &self.server_url)
            .field("token", &"[REDACTED]")
            .finish()
    }
}

fn parse_bool(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn normalize_agent_ws_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    let converted = if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{rest}")
    } else if trimmed.starts_with("wss://") || trimmed.starts_with("ws://") {
        trimmed.to_string()
    } else {
        format!("wss://{trimmed}")
    };

    if converted.ends_with("/api/agent/ws") {
        converted
    } else {
        format!("{converted}/api/agent/ws")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_parsing_defaults_and_aliases() {
        let mut env = HashMap::new();
        env.insert("REFIT_ADMIN_PASSWORD".into(), "secret123".into());
        env.insert("REFIT_SECURE_COOKIE".into(), "true".into());
        env.insert(
            "REFIT_PUBLIC_URL".into(),
            "https://refit.homelab.local/".into(),
        );

        let cfg = ServerConfig::from_env_map("0.0.0.0:8080".into(), PathBuf::from("/data"), &env);
        assert_eq!(cfg.password.as_deref(), Some("secret123"));
        assert!(cfg.secure_cookie);
        assert_eq!(cfg.auth_mode, AuthMode::Password);
        assert_eq!(cfg.forward_auth_header, None);
        assert!(!cfg.trust_proxy_headers);
        assert_eq!(
            cfg.agent_ws_url(Some("ignored:8080"), Some("http")),
            "wss://refit.homelab.local/api/agent/ws"
        );
    }

    #[test]
    fn forward_auth_env_detection() {
        let mut env = HashMap::new();
        env.insert("REFIT_TRUST_FORWARD_AUTH".into(), "X-Auth-User".into());

        let cfg = ServerConfig::from_env_map("0.0.0.0:8080".into(), PathBuf::from("/data"), &env);
        assert_eq!(cfg.auth_mode, AuthMode::ForwardAuth);
        assert_eq!(cfg.forward_auth_header.as_deref(), Some("X-Auth-User"));
        assert!(cfg.trust_proxy_headers);

        let mut env2 = HashMap::new();
        env2.insert("REFIT_AUTH_MODE".into(), "forward_auth".into());
        let cfg2 = ServerConfig::from_env_map("0.0.0.0:8080".into(), PathBuf::from("/data"), &env2);
        assert_eq!(cfg2.auth_mode, AuthMode::ForwardAuth);
        assert_eq!(cfg2.forward_auth_header.as_deref(), Some("Remote-User"));
        assert!(cfg2.trust_proxy_headers);

        // Explicit REFIT_TRUST_PROXY_HEADERS overrides defaults in both modes.
        let mut env3 = HashMap::new();
        env3.insert("REFIT_TRUST_PROXY_HEADERS".into(), "true".into());
        let cfg3 = ServerConfig::from_env_map("0.0.0.0:8080".into(), PathBuf::from("/data"), &env3);
        assert_eq!(cfg3.auth_mode, AuthMode::Password);
        assert!(cfg3.trust_proxy_headers);

        let mut env4 = HashMap::new();
        env4.insert("REFIT_AUTH_MODE".into(), "forward_auth".into());
        env4.insert("REFIT_TRUST_PROXY_HEADERS".into(), "false".into());
        let cfg4 = ServerConfig::from_env_map("0.0.0.0:8080".into(), PathBuf::from("/data"), &env4);
        assert_eq!(cfg4.auth_mode, AuthMode::ForwardAuth);
        assert!(!cfg4.trust_proxy_headers);
    }

    #[test]
    fn compose_snippet_infers_ws_url_from_request_host() {
        let cfg = ServerConfig::from_env_map(
            "0.0.0.0:8080".into(),
            PathBuf::from("/data"),
            &HashMap::new(),
        );
        let snippet = cfg.build_agent_compose_snippet(
            "nas",
            "tok_abc",
            Some("10.0.0.2:8080"),
            Some("http"),
        );
        assert!(snippet.contains("services:\n  refit-agent:\n    image: ghcr.io/xxllllll/refit:latest\n"));
        assert!(snippet.contains("\n    environment:\n      REFIT_SERVER_URL: \"ws://10.0.0.2:8080/api/agent/ws\"\n"));
        assert!(snippet.contains("\n      REFIT_AGENT_TOKEN: \"tok_abc\"\n"));
        assert!(snippet.contains("\n    volumes:\n      - /var/run/docker.sock:/var/run/docker.sock\n"));
    }
}
