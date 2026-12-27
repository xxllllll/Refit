//! Single-owner authentication (`Password` with Argon2id + signed HttpOnly cookie,
//! or `ForwardAuth` via trusted proxy header) and per-IP login rate limiting.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use argon2::Argon2;
use argon2::password_hash::rand_core::OsRng as ArgonOsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use axum::Json;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use refit_protocol::{ApiError, AuthMode};
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::config::ServerConfig;
use crate::crypto::{MasterKey, constant_time_eq_str, generate_random_token, hmac_sha256_hex};
use crate::db::{Database, SETTING_PASSWORD_HASH, SETTING_SESSION_SECRET};
use crate::state::AppState;

pub const SESSION_COOKIE_NAME: &str = "refit_session";
const SESSION_TTL_SECS: i64 = 7 * 24 * 3600;
const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);
const RATE_LIMIT_MAX_ATTEMPTS: usize = 5;

/// Sliding-window per-IP rate limiter for login attempts.
#[derive(Debug)]
pub struct LoginRateLimiter {
    window: Duration,
    max_attempts: usize,
    attempts: RwLock<HashMap<String, VecDeque<Instant>>>,
}

impl LoginRateLimiter {
    pub fn new(window: Duration, max_attempts: usize) -> Self {
        Self {
            window,
            max_attempts,
            attempts: RwLock::new(HashMap::new()),
        }
    }

    /// Returns `true` if the IP is currently rate-limited.
    pub async fn is_limited(&self, ip: &str) -> bool {
        let now = Instant::now();
        let mut map = self.attempts.write().await;
        let Some(queue) = map.get_mut(ip) else {
            return false;
        };
        while queue
            .front()
            .is_some_and(|ts| now.duration_since(*ts) >= self.window)
        {
            queue.pop_front();
        }
        let limited = queue.len() >= self.max_attempts;
        if queue.is_empty() {
            map.remove(ip);
        }
        limited
    }

    /// Record a failed login attempt for `ip`.
    pub async fn record_failure(&self, ip: &str) {
        let now = Instant::now();
        let mut map = self.attempts.write().await;
        let queue = map.entry(ip.to_string()).or_default();
        while queue
            .front()
            .is_some_and(|ts| now.duration_since(*ts) >= self.window)
        {
            queue.pop_front();
        }
        queue.push_back(now);
    }

    /// Clear failure history after a successful login.
    pub async fn clear(&self, ip: &str) {
        self.attempts.write().await.remove(ip);
    }

    /// Prune expired entries across all IPs to bound memory.
    pub async fn cleanup_expired(&self) {
        let now = Instant::now();
        let mut map = self.attempts.write().await;
        map.retain(|_, queue| {
            while queue
                .front()
                .is_some_and(|ts| now.duration_since(*ts) >= self.window)
            {
                queue.pop_front();
            }
            !queue.is_empty()
        });
    }
}

#[derive(Debug, Clone)]
pub enum AuthCheckError {
    InvalidPassword,
    WeakPassword(String),
    UnsupportedInForwardAuth,
    Internal(String),
}

pub struct AuthManager {
    db: Database,
    crypto: MasterKey,
    auth_mode: AuthMode,
    forward_auth_header: Option<String>,
    secure_cookie: bool,
    trust_proxy_headers: bool,
    session_secret: RwLock<String>,
    sessions: RwLock<HashMap<String, DateTime<Utc>>>,
    rate_limiter: LoginRateLimiter,
}

impl AuthManager {
    /// Initialize authentication state:
    /// - Ensure an AEAD-encrypted session HMAC secret exists in `settings`.
    /// - In `Password` mode, ensure `auth.password_hash` exists (initializing from
    ///   `REFIT_PASSWORD` / `REFIT_ADMIN_PASSWORD` on first boot, or refusing to start).
    pub async fn init(db: Database, crypto: MasterKey, config: &ServerConfig) -> Result<Self> {
        let session_secret = load_or_init_session_secret(&db, &crypto).await?;

        if config.auth_mode == AuthMode::Password {
            let existing_hash = db.get_setting(SETTING_PASSWORD_HASH).await?;
            if existing_hash.is_none() {
                let bootstrap_pw = config
                    .password
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        anyhow!(
                            "首次以口令模式启动必须设置 REFIT_PASSWORD（或 REFIT_ADMIN_PASSWORD），或配置 REFIT_TRUST_FORWARD_AUTH / REFIT_AUTH_MODE=forward_auth"
                        )
                    })?
                    .to_string();

                let hash = hash_password_async(bootstrap_pw).await?;
                db.set_setting(SETTING_PASSWORD_HASH, &hash).await?;
                info!("initialized single-owner Argon2id password hash from environment");
            }
        } else {
            info!(
                header = config.forward_auth_header.as_deref().unwrap_or("Remote-User"),
                "running in forward_auth mode"
            );
        }

        Ok(Self {
            db,
            crypto,
            auth_mode: config.auth_mode,
            forward_auth_header: config.forward_auth_header.clone(),
            secure_cookie: config.secure_cookie,
            trust_proxy_headers: config.trust_proxy_headers,
            session_secret: RwLock::new(session_secret),
            sessions: RwLock::new(HashMap::new()),
            rate_limiter: LoginRateLimiter::new(RATE_LIMIT_WINDOW, RATE_LIMIT_MAX_ATTEMPTS),
        })
    }

    pub fn auth_mode(&self) -> AuthMode {
        self.auth_mode
    }

    pub fn trust_proxy_headers(&self) -> bool {
        self.trust_proxy_headers
    }

    pub fn rate_limiter(&self) -> &LoginRateLimiter {
        &self.rate_limiter
    }

    /// Spawn periodic background cleanup for expired sessions and rate-limit buckets.
    pub fn spawn_cleanup_task(self: &Arc<Self>, shutdown: CancellationToken) {
        let mgr = Arc::clone(self);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(300));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = shutdown.cancelled() => break,
                    _ = ticker.tick() => {
                        mgr.cleanup_expired_sessions().await;
                        mgr.rate_limiter.cleanup_expired().await;
                    }
                }
            }
        });
    }

    pub async fn cleanup_expired_sessions(&self) {
        let now = Utc::now();
        self.sessions.write().await.retain(|_, exp| *exp > now);
    }

    /// Verify a candidate password against the stored Argon2id hash on a blocking pool thread.
    pub async fn verify_password(&self, candidate: &str) -> Result<bool> {
        let Some(stored) = self.db.get_setting(SETTING_PASSWORD_HASH).await? else {
            return Ok(false);
        };
        verify_password_async(stored, candidate.to_string()).await
    }

    /// Create a new signed session cookie value and register it with TTL.
    pub async fn create_session(&self) -> Result<String> {
        let sid = generate_random_token(24);
        let exp = Utc::now() + chrono::Duration::seconds(SESSION_TTL_SECS);
        let exp_unix = exp.timestamp();
        let payload = format!("v1.{sid}.{exp_unix}");

        let secret = self.session_secret.read().await.clone();
        let sig = hmac_sha256_hex(&secret, payload.as_bytes())?;
        let token = format!("{payload}.{sig}");

        self.sessions.write().await.insert(sid, exp);
        Ok(token)
    }

    /// Revoke the session referenced by the request's cookie, if present.
    pub async fn revoke_from_headers(&self, headers: &HeaderMap) {
        if let Some(token) = extract_session_cookie(headers)
            && let Some(sid) = parse_sid(&token)
        {
            self.sessions.write().await.remove(sid);
        }
    }

    /// Verify password change, update Argon2id hash, rotate session secret,
    /// invalidate all existing sessions, and return a fresh session token for the caller.
    pub async fn change_password(
        &self,
        current_password: &str,
        new_password: &str,
    ) -> std::result::Result<String, AuthCheckError> {
        if self.auth_mode != AuthMode::Password {
            return Err(AuthCheckError::UnsupportedInForwardAuth);
        }

        if new_password.chars().count() < 6 {
            return Err(AuthCheckError::WeakPassword(
                "新口令长度不能少于 6 位".to_string(),
            ));
        }

        let valid = self
            .verify_password(current_password)
            .await
            .map_err(|e| AuthCheckError::Internal(e.to_string()))?;
        if !valid {
            return Err(AuthCheckError::InvalidPassword);
        }

        let new_hash = hash_password_async(new_password.to_string())
            .await
            .map_err(|e| AuthCheckError::Internal(e.to_string()))?;
        let new_secret = generate_random_token(32);
        let enc_secret = self
            .crypto
            .encrypt_string(&new_secret, SETTING_SESSION_SECRET)
            .map_err(|e| AuthCheckError::Internal(e.to_string()))?;

        self.db
            .set_settings_batch(&[
                (SETTING_PASSWORD_HASH, &new_hash),
                (SETTING_SESSION_SECRET, &enc_secret),
            ])
            .await
            .map_err(|e| AuthCheckError::Internal(e.to_string()))?;

        *self.session_secret.write().await = new_secret;
        self.sessions.write().await.clear();

        self.create_session()
            .await
            .map_err(|e| AuthCheckError::Internal(e.to_string()))
    }

    /// Check whether the incoming HTTP headers represent an authenticated owner.
    pub async fn is_authenticated(&self, headers: &HeaderMap) -> bool {
        match self.auth_mode {
            AuthMode::ForwardAuth => {
                let header_name = self
                    .forward_auth_header
                    .as_deref()
                    .unwrap_or("Remote-User");
                headers
                    .get(header_name)
                    .and_then(|v| v.to_str().ok())
                    .map(str::trim)
                    .is_some_and(|v| !v.is_empty())
            }
            AuthMode::Password => {
                let Some(token) = extract_session_cookie(headers) else {
                    return false;
                };
                self.validate_session_token(&token).await
            }
        }
    }

    pub async fn validate_session_token(&self, token: &str) -> bool {
        let parts: Vec<&str> = token.split('.').collect();
        if parts.len() != 4 || parts[0] != "v1" {
            return false;
        }
        let sid = parts[1];
        let Ok(exp_unix) = parts[2].parse::<i64>() else {
            return false;
        };
        let sig = parts[3];

        let now = Utc::now();
        if exp_unix <= now.timestamp() {
            return false;
        }

        let payload = format!("v1.{sid}.{exp_unix}");
        let secret = self.session_secret.read().await.clone();
        let Ok(expected_sig) = hmac_sha256_hex(&secret, payload.as_bytes()) else {
            return false;
        };
        if !constant_time_eq_str(&expected_sig, sig) {
            return false;
        }

        let sessions = self.sessions.read().await;
        sessions.get(sid).is_some_and(|exp| *exp > now)
    }

    pub fn build_session_cookie_header(&self, token: &str) -> String {
        let mut cookie = format!(
            "{SESSION_COOKIE_NAME}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={SESSION_TTL_SECS}"
        );
        if self.secure_cookie {
            cookie.push_str("; Secure");
        }
        cookie
    }

    pub fn build_clear_cookie_header(&self) -> String {
        let mut cookie = format!(
            "{SESSION_COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0"
        );
        if self.secure_cookie {
            cookie.push_str("; Secure");
        }
        cookie
    }
}

/// Axum middleware enforcing single-owner authentication on protected API routes.
pub async fn require_auth(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    if state.auth.is_authenticated(req.headers()).await {
        return next.run(req).await;
    }

    (
        StatusCode::UNAUTHORIZED,
        Json(ApiError {
            code: "unauthorized".to_string(),
            message: "未登录或会话已过期".to_string(),
        }),
    )
        .into_response()
}

/// Extract a client IP key for login rate limiting.
///
/// Proxy forwarding headers (`X-Forwarded-For`, `X-Real-IP`) are only honored
/// when `trust_proxy_headers` is `true`; otherwise the real TCP peer IP (or
/// `"local"` fallback in non-socket tests) is used to prevent spoofed headers.
pub fn extract_client_ip(
    headers: &HeaderMap,
    peer_ip: Option<String>,
    trust_proxy_headers: bool,
) -> String {
    if trust_proxy_headers {
        if let Some(xff) = headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return xff.to_string();
        }
        if let Some(real_ip) = headers
            .get("x-real-ip")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return real_ip.to_string();
        }
    }
    peer_ip.unwrap_or_else(|| "local".to_string())
}

fn extract_session_cookie(headers: &HeaderMap) -> Option<String> {
    for val in headers.get_all(axum::http::header::COOKIE) {
        let Ok(raw) = val.to_str() else {
            continue;
        };
        for part in raw.split(';') {
            let trimmed = part.trim();
            if let Some(v) = trimmed.strip_prefix(&format!("{SESSION_COOKIE_NAME}="))
                && !v.is_empty()
            {
                return Some(v.to_string());
            }
        }
    }
    None
}

fn parse_sid(token: &str) -> Option<&str> {
    let mut parts = token.split('.');
    let ver = parts.next()?;
    let sid = parts.next()?;
    if ver == "v1" && !sid.is_empty() {
        Some(sid)
    } else {
        None
    }
}

fn hash_password(password: &str) -> Result<String> {
    if password.is_empty() {
        bail!("password cannot be empty");
    }
    let salt = SaltString::generate(&mut ArgonOsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| anyhow!("failed to hash password with Argon2id: {e}"))
}

async fn hash_password_async(password: String) -> Result<String> {
    tokio::task::spawn_blocking(move || hash_password(&password))
        .await
        .map_err(|e| anyhow!("Argon2id hashing task panicked: {e}"))?
}

async fn verify_password_async(stored: String, candidate: String) -> Result<bool> {
    tokio::task::spawn_blocking(move || {
        let parsed = PasswordHash::new(&stored)
            .map_err(|e| anyhow!("stored Argon2id hash is malformed: {e}"))?;
        Ok(Argon2::default()
            .verify_password(candidate.as_bytes(), &parsed)
            .is_ok())
    })
    .await
    .map_err(|e| anyhow!("Argon2id verification task panicked: {e}"))?
}

async fn load_or_init_session_secret(db: &Database, crypto: &MasterKey) -> Result<String> {
    if let Some(raw) = db.get_setting(SETTING_SESSION_SECRET).await? {
        if MasterKey::is_encrypted_string(&raw) {
            return crypto
                .decrypt_string(&raw, SETTING_SESSION_SECRET)
                .context("failed to decrypt stored session secret");
        }
        warn!("found unencrypted legacy session secret; re-encrypting");
        let enc = crypto.encrypt_string(&raw, SETTING_SESSION_SECRET)?;
        db.set_setting(SETTING_SESSION_SECRET, &enc).await?;
        return Ok(raw);
    }

    let secret = generate_random_token(32);
    let enc = crypto.encrypt_string(&secret, SETTING_SESSION_SECRET)?;
    db.set_setting(SETTING_SESSION_SECRET, &enc).await?;
    Ok(secret)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use axum::http::HeaderValue;

    use super::*;

    fn password_cfg(pw: Option<&str>) -> ServerConfig {
        ServerConfig {
            addr: "127.0.0.1:0".into(),
            data_dir: PathBuf::from("/tmp"),
            password: pw.map(str::to_string),
            master_key: None,
            secure_cookie: false,
            auth_mode: AuthMode::Password,
            forward_auth_header: None,
            trust_proxy_headers: false,
            public_url: None,
        }
    }

    #[tokio::test]
    async fn password_mode_requires_bootstrap_password_and_validates_sessions() {
        let db = Database::connect_in_memory().await.unwrap();
        let key = MasterKey::from_bytes([1u8; 32]);

        // First boot without password must fail clearly.
        assert!(AuthManager::init(db.clone(), key.clone(), &password_cfg(None))
            .await
            .is_err());

        let auth = AuthManager::init(db.clone(), key.clone(), &password_cfg(Some("init-pass-99")))
            .await
            .unwrap();
        assert!(auth.verify_password("init-pass-99").await.unwrap());
        assert!(!auth.verify_password("wrong").await.unwrap());

        // Session cookie creation & verification.
        let token = auth.create_session().await.unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::COOKIE,
            HeaderValue::from_str(&format!("{SESSION_COOKIE_NAME}={token}")).unwrap(),
        );
        assert!(auth.is_authenticated(&headers).await);

        // Tampered token rejected.
        let mut bad_headers = HeaderMap::new();
        bad_headers.insert(
            axum::http::header::COOKIE,
            HeaderValue::from_str(&format!("{SESSION_COOKIE_NAME}={token}x")).unwrap(),
        );
        assert!(!auth.is_authenticated(&bad_headers).await);

        // Password change rotates secret and invalidates old session.
        let new_token = auth
            .change_password("init-pass-99", "new-strong-pw")
            .await
            .unwrap();
        assert!(!auth.is_authenticated(&headers).await);
        assert!(auth.verify_password("new-strong-pw").await.unwrap());

        let mut new_headers = HeaderMap::new();
        new_headers.insert(
            axum::http::header::COOKIE,
            HeaderValue::from_str(&format!("{SESSION_COOKIE_NAME}={new_token}")).unwrap(),
        );
        assert!(auth.is_authenticated(&new_headers).await);

        // Logout revokes session.
        auth.revoke_from_headers(&new_headers).await;
        assert!(!auth.is_authenticated(&new_headers).await);
    }

    #[tokio::test]
    async fn rate_limiter_blocks_after_threshold_and_clears_on_success() {
        let limiter = LoginRateLimiter::new(Duration::from_secs(60), 3);
        assert!(!limiter.is_limited("1.2.3.4").await);
        limiter.record_failure("1.2.3.4").await;
        limiter.record_failure("1.2.3.4").await;
        assert!(!limiter.is_limited("1.2.3.4").await);
        limiter.record_failure("1.2.3.4").await;
        assert!(limiter.is_limited("1.2.3.4").await);
        assert!(!limiter.is_limited("5.6.7.8").await);

        limiter.clear("1.2.3.4").await;
        assert!(!limiter.is_limited("1.2.3.4").await);
    }

    #[tokio::test]
    async fn forward_auth_mode_accepts_non_empty_header_and_rejects_missing() {
        let db = Database::connect_in_memory().await.unwrap();
        let key = MasterKey::from_bytes([2u8; 32]);
        let cfg = ServerConfig {
            addr: "127.0.0.1:0".into(),
            data_dir: PathBuf::from("/tmp"),
            password: None,
            master_key: None,
            secure_cookie: false,
            auth_mode: AuthMode::ForwardAuth,
            forward_auth_header: Some("X-Forwarded-User".into()),
            trust_proxy_headers: true,
            public_url: None,
        };

        let auth = AuthManager::init(db, key, &cfg).await.unwrap();
        assert_eq!(auth.auth_mode(), AuthMode::ForwardAuth);

        let empty = HeaderMap::new();
        assert!(!auth.is_authenticated(&empty).await);

        let mut blank = HeaderMap::new();
        blank.insert("X-Forwarded-User", HeaderValue::from_static("   "));
        assert!(!auth.is_authenticated(&blank).await);

        let mut ok = HeaderMap::new();
        ok.insert("x-forwarded-user", HeaderValue::from_static("owner"));
        assert!(auth.is_authenticated(&ok).await);
    }

    #[test]
    fn extract_client_ip_respects_trust_proxy_headers_flag() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("203.0.113.10, 10.0.0.1"),
        );
        headers.insert("x-real-ip", HeaderValue::from_static("198.51.100.7"));

        // When untrusted, spoofed proxy headers are ignored and real peer IP is used.
        assert_eq!(
            extract_client_ip(&headers, Some("192.168.1.50".into()), false),
            "192.168.1.50"
        );
        assert_eq!(extract_client_ip(&headers, None, false), "local");

        // When trusted, X-Forwarded-For (first hop) takes precedence over X-Real-IP and peer IP.
        assert_eq!(
            extract_client_ip(&headers, Some("192.168.1.50".into()), true),
            "203.0.113.10"
        );

        let mut only_real = HeaderMap::new();
        only_real.insert("x-real-ip", HeaderValue::from_static("198.51.100.7"));
        assert_eq!(
            extract_client_ip(&only_real, Some("192.168.1.50".into()), true),
            "198.51.100.7"
        );
    }
}
