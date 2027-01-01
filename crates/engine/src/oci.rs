//! Pure-async OCI Distribution v2 pull-less digest detection client,
//! image reference normalization, registry scope matching, credential
//! verification, Docker config.json credential import, and bounded TTL digest cache.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use futures_util::stream::{self, StreamExt};
use refit_protocol::CredentialVerifyStatus;
use refit_protocol::rpc::RegistryAuth;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue, WWW_AUTHENTICATE};
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use thiserror::Error;
use tracing::debug;
use url::Url;

/// Canonical Docker Hub distribution registry hostname.
pub const DOCKER_HUB_REGISTRY: &str = "registry-1.docker.io";

/// Canonical Docker Hub scope hostname used for scope matching and display.
pub const DOCKER_HUB_SCOPE_HOST: &str = "docker.io";

/// Default upper bound for cached remote manifest digests.
pub const DEFAULT_CACHE_MAX_ENTRIES: usize = 1024;

/// Default TTL for cached remote manifest digests (5 minutes).
pub const DEFAULT_CACHE_TTL: Duration = Duration::from_secs(300);

/// Default bounded concurrency for batch OCI digest detection.
pub const DEFAULT_DETECT_CONCURRENCY: usize = 6;

const OCI_INDEX_MEDIA_TYPE: &str = "application/vnd.oci.image.index.v1+json";
const DOCKER_MANIFEST_LIST_MEDIA_TYPE: &str =
    "application/vnd.docker.distribution.manifest.list.v2+json";

const MANIFEST_ACCEPT_HEADER: &str = "application/vnd.oci.image.index.v1+json, application/vnd.docker.distribution.manifest.list.v2+json, application/vnd.oci.image.manifest.v1+json, application/vnd.docker.distribution.manifest.v2+json";

/// Normalized OCI image reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRef {
    /// Distribution v2 registry host used for OCI HTTP calls (e.g. `registry-1.docker.io`, `ghcr.io`, `localhost:5000`).
    pub registry: String,
    /// Repository path (e.g. `library/nginx`, `org/app`).
    pub repository: String,
    /// Tag or immutable digest reference (e.g. `latest`, `1.27-alpine`, `sha256:...`).
    pub tag: String,
    /// Canonical scope path without tag (e.g. `docker.io/library/nginx`, `ghcr.io/org/app`).
    pub canonical_scope: String,
}

impl ImageRef {
    /// Returns `true` when this reference pins an immutable manifest digest (`sha256:...`).
    pub fn is_digest_pinned(&self) -> bool {
        self.tag.starts_with("sha256:") || self.tag.starts_with("sha512:")
    }
}

/// Credential entry parsed from Docker's `config.json`.
#[derive(Clone, PartialEq, Eq)]
pub struct DockerConfigCredential {
    pub scope: String,
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for DockerConfigCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DockerConfigCredential")
            .field("scope", &self.scope)
            .field("username", &self.username)
            .field("password", &"[REDACTED]")
            .finish()
    }
}

/// Structured classification of OCI Distribution v2 query errors.
#[derive(Debug, Clone, Error)]
pub enum OciError {
    #[error("镜像引用无效: {0}")]
    InvalidImageRef(String),
    #[error("仓库认证失败 (401 Unauthorized): {0}")]
    Unauthorized(String),
    #[error("仓库访问被拒绝 (403 Forbidden): {0}")]
    Forbidden(String),
    #[error("远端未找到镜像或标签 (404 Not Found): {0}")]
    NotFound(String),
    #[error("仓库请求触发限流 (429 Too Many Requests): {0}")]
    RateLimited(String),
    #[error("仓库服务端错误 ({status}): {detail}")]
    RegistryServer { status: u16, detail: String },
    #[error("仓库请求超时: {0}")]
    Timeout(String),
    #[error("仓库网络通信失败: {0}")]
    Network(String),
    #[error("仓库响应协议异常: {0}")]
    Protocol(String),
}

/// Target platform used when resolving multi-arch Manifest Lists / OCI Image Indexes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Platform {
    pub os: String,
    pub arch: String,
    pub variant: Option<String>,
}

impl Platform {
    pub fn new(os: impl Into<String>, arch: impl Into<String>, variant: Option<String>) -> Self {
        Self {
            os: os.into(),
            arch: arch.into(),
            variant,
        }
    }

    /// Return `<arch>/<variant>` when a variant is present (e.g. `arm64/v8`),
    /// or `<arch>` otherwise (e.g. `amd64`).
    pub fn arch_with_variant(&self) -> String {
        match &self.variant {
            Some(v) if !v.is_empty() => format!("{}/{}", self.arch, v),
            _ => self.arch.clone(),
        }
    }

    fn cache_key(&self) -> String {
        match &self.variant {
            Some(v) if !v.is_empty() => format!("{}/{}/{}", self.os, self.arch, v),
            _ => format!("{}/{}", self.os, self.arch),
        }
    }
}

impl std::fmt::Display for Platform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.cache_key())
    }
}

/// Digest information returned by the remote OCI registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteDigest {
    /// Top-level manifest or index digest (`Docker-Content-Digest`).
    pub top_digest: String,
    /// Platform-specific child manifest digest when top-level was a multi-arch index.
    pub platform_digest: Option<String>,
}

impl RemoteDigest {
    /// Returns `true` if any local digest matches either the top-level index digest
    /// or the resolved platform-specific manifest digest.
    pub fn matches_any_local(&self, local_digests: &[String]) -> bool {
        local_digests.iter().any(|local| {
            local == &self.top_digest
                || self
                    .platform_digest
                    .as_deref()
                    .is_some_and(|child| local == child)
        })
    }
}

fn is_docker_hub_host(host: &str) -> bool {
    matches!(
        host,
        "docker.io" | "index.docker.io" | "registry-1.docker.io" | "registry.hub.docker.com"
    )
}

/// Normalize a Docker / OCI image reference string into its canonical components.
///
/// Handles:
/// - `docker.io` / `index.docker.io` / `registry-1.docker.io` normalization to `registry-1.docker.io`
/// - Official single-segment images (`nginx` -> `library/nginx`, default tag `latest`)
/// - Private registries with ports (`localhost:5000/app:v1`, `127.0.0.1:5000/team/app`)
/// - Digest-pinned references (`nginx@sha256:...`, `ghcr.io/org/app:v1@sha256:...`)
pub fn normalize_image_ref(image_ref: &str) -> Result<ImageRef> {
    let trimmed = image_ref.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("镜像引用不能为空"));
    }
    if trimmed.contains("://") {
        return Err(anyhow!("镜像引用不应包含协议前缀: {trimmed}"));
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err(anyhow!("镜像引用不能包含空白字符: {trimmed}"));
    }
    if crate::docker::is_bare_digest_id(trimmed) {
        return Err(anyhow!("镜像引用为本地镜像 ID，缺少仓库名称: {trimmed}"));
    }

    let (name_part, tag) = if let Some((before_at, digest)) = trimmed.split_once('@') {
        let digest = digest.trim();
        if digest.is_empty() || !digest.contains(':') {
            return Err(anyhow!("镜像引用中的 digest 格式无效: {trimmed}"));
        }
        let (repo_without_tag, _) = split_tag(before_at)?;
        (repo_without_tag, digest.to_string())
    } else {
        let (repo_without_tag, maybe_tag) = split_tag(trimmed)?;
        (repo_without_tag, maybe_tag.unwrap_or("latest").to_string())
    };

    if name_part.is_empty() {
        return Err(anyhow!("镜像引用缺少仓库名称: {trimmed}"));
    }

    let (registry, repository) = match name_part.split_once('/') {
        None => (
            DOCKER_HUB_REGISTRY.to_string(),
            format!("library/{}", name_part.to_ascii_lowercase()),
        ),
        Some((first, rest)) => {
            if rest.is_empty() {
                return Err(anyhow!("镜像引用缺少仓库路径: {trimmed}"));
            }
            let is_registry = first == "localhost" || first.contains('.') || first.contains(':');
            if is_registry {
                let host = first.to_ascii_lowercase();
                if is_docker_hub_host(&host) {
                    let repo = if rest.contains('/') {
                        rest.to_string()
                    } else {
                        format!("library/{rest}")
                    };
                    (DOCKER_HUB_REGISTRY.to_string(), repo)
                } else {
                    (host, rest.to_string())
                }
            } else {
                (DOCKER_HUB_REGISTRY.to_string(), name_part.to_string())
            }
        }
    };

    let canonical_host = if registry == DOCKER_HUB_REGISTRY {
        DOCKER_HUB_SCOPE_HOST
    } else {
        registry.as_str()
    };
    let canonical_scope = format!("{canonical_host}/{repository}");

    Ok(ImageRef {
        registry,
        repository,
        tag,
        canonical_scope,
    })
}

fn split_tag(input: &str) -> Result<(&str, Option<&str>)> {
    let last_slash = input.rfind('/');
    let last_colon = input.rfind(':');
    match (last_colon, last_slash) {
        (Some(colon), Some(slash)) if colon > slash => {
            let tag = &input[colon + 1..];
            if tag.is_empty() {
                return Err(anyhow!("镜像标签不能为空: {input}"));
            }
            Ok((&input[..colon], Some(tag)))
        }
        (Some(colon), None) => {
            let tag = &input[colon + 1..];
            if tag.is_empty() {
                return Err(anyhow!("镜像标签不能为空: {input}"));
            }
            Ok((&input[..colon], Some(tag)))
        }
        _ => Ok((input, None)),
    }
}

/// Normalize a registry scope string (e.g. `https://index.docker.io/v1/`,
/// `registry-1.docker.io/myorg/`, `ghcr.io/Org`) into a comparable path prefix.
fn normalize_scope_string(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    if s.is_empty() {
        return None;
    }

    if let Some(rest) = s.strip_prefix("https://") {
        s = rest;
    } else if let Some(rest) = s.strip_prefix("http://") {
        s = rest;
    }

    let s = s.trim_end_matches('/');
    if s.is_empty() {
        return None;
    }

    let (host_raw, path_raw) = match s.split_once('/') {
        Some((h, p)) => (h, Some(p.trim_matches('/'))),
        None => (s, None),
    };

    let host_lower = host_raw.to_ascii_lowercase();
    let canonical_host = if is_docker_hub_host(&host_lower) {
        DOCKER_HUB_SCOPE_HOST.to_string()
    } else {
        host_lower
    };

    match path_raw {
        None | Some("") => Some(canonical_host),
        Some("v1" | "v2") if canonical_host == DOCKER_HUB_SCOPE_HOST => Some(canonical_host),
        Some(path) => Some(format!("{canonical_host}/{path}")),
    }
}

/// Match an `image_ref` against a list of configured registry `scopes` using
/// longest path-boundary prefix matching.
///
/// - Normalizes `docker.io`, `index.docker.io`, `registry-1.docker.io` (and
///   Docker's `https://index.docker.io/v1/` form) interchangeably.
/// - Enforces strict `/` path boundaries so `ghcr.io/ab` never matches `ghcr.io/abc`.
/// - Returns the original un-normalized `&'a str` from `scopes` on match.
pub fn match_registry_scope<'a>(scopes: &'a [String], image_ref: &str) -> Option<&'a str> {
    let target = match normalize_image_ref(image_ref) {
        Ok(parsed) => parsed.canonical_scope,
        Err(_) => normalize_scope_string(image_ref)?,
    };

    let mut best: Option<(usize, &'a str)> = None;
    for raw_scope in scopes {
        let Some(norm_scope) = normalize_scope_string(raw_scope) else {
            continue;
        };
        let is_match = target == norm_scope
            || (target.len() > norm_scope.len()
                && target.starts_with(&norm_scope)
                && target.as_bytes().get(norm_scope.len()) == Some(&b'/'));

        if is_match {
            let score = norm_scope.len();
            if best.is_none_or(|(best_len, _)| score > best_len) {
                best = Some((score, raw_scope.as_str()));
            }
        }
    }

    best.map(|(_, s)| s)
}

/// Compute a non-reversible SHA-256 fingerprint of optional credentials so
/// cache keys NEVER embed plaintext passwords or usernames.
pub(crate) fn auth_fingerprint(auth: Option<&RegistryAuth>) -> String {
    let Some(auth) = auth else {
        return "anon".to_string();
    };
    let mut hasher = Sha256::new();
    hasher.update(auth.username.as_bytes());
    hasher.update([0u8]);
    hasher.update(auth.password.as_bytes());
    hex::encode(hasher.finalize())
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DigestCacheKey {
    registry: String,
    repository: String,
    tag: String,
    platform: String,
    auth_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CachedRemoteDigest {
    digest: RemoteDigest,
    /// `true` when the remote response was a multi-arch index whose child
    /// platform digest was intentionally skipped because the caller already
    /// matched `top_digest`. Subsequent callers that do not match `top_digest`
    /// must bypass this partial entry, resolve the child digest, and upgrade
    /// the shared cache entry.
    child_unresolved: bool,
}

#[derive(Debug, Clone)]
struct DigestCacheEntry {
    value: CachedRemoteDigest,
    inserted_at: Instant,
    last_used_seq: u64,
}

/// Bounded-capacity, TTL-expiring digest cache with LRU eviction.
#[derive(Debug)]
struct DigestCache {
    max_entries: usize,
    ttl: Duration,
    seq: u64,
    entries: HashMap<DigestCacheKey, DigestCacheEntry>,
}

impl DigestCache {
    fn new(max_entries: usize, ttl: Duration) -> Self {
        Self {
            max_entries: max_entries.max(1),
            ttl,
            seq: 0,
            entries: HashMap::new(),
        }
    }

    fn get(&mut self, key: &DigestCacheKey, now: Instant) -> Option<CachedRemoteDigest> {
        let expired = self
            .entries
            .get(key)
            .is_some_and(|e| now.saturating_duration_since(e.inserted_at) >= self.ttl);
        if expired {
            self.entries.remove(key);
            return None;
        }
        if let Some(entry) = self.entries.get_mut(key) {
            self.seq = self.seq.wrapping_add(1);
            entry.last_used_seq = self.seq;
            return Some(entry.value.clone());
        }
        None
    }

    fn insert(&mut self, key: DigestCacheKey, value: CachedRemoteDigest, now: Instant) {
        // Evict expired items first.
        let ttl = self.ttl;
        self.entries
            .retain(|_, entry| now.saturating_duration_since(entry.inserted_at) < ttl);

        // Under concurrent requests for the same key, never downgrade an already-resolved
        // multi-arch entry back into a `child_unresolved` entry for the same `top_digest`.
        if value.child_unresolved
            && let Some(existing) = self.entries.get(&key)
            && !existing.value.child_unresolved
            && existing.value.digest.top_digest == value.digest.top_digest
        {
            return;
        }

        // If still at capacity and inserting a new key, evict least-recently used.
        if !self.entries.contains_key(&key)
            && self.entries.len() >= self.max_entries
            && let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.last_used_seq)
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&oldest_key);
        }

        self.seq = self.seq.wrapping_add(1);
        self.entries.insert(
            key,
            DigestCacheEntry {
                value,
                inserted_at: now,
                last_used_seq: self.seq,
            },
        );
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Parsed HTTP `WWW-Authenticate` challenge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AuthChallenge {
    Bearer {
        realm: String,
        service: Option<String>,
        scope: Option<String>,
    },
    Basic {
        realm: Option<String>,
    },
}

/// Parse an HTTP `WWW-Authenticate` header supporting Bearer and Basic challenges.
pub(crate) fn parse_www_authenticate(header: &str) -> Option<AuthChallenge> {
    let trimmed = header.trim();
    if trimmed.is_empty() {
        return None;
    }

    let (scheme, rest) = match trimmed.split_once(char::is_whitespace) {
        Some((s, r)) => (s.trim(), r.trim()),
        None => (trimmed, ""),
    };

    if scheme.eq_ignore_ascii_case("bearer") {
        let params = parse_auth_params(rest);
        let realm = params.get("realm")?.clone();
        if realm.is_empty() {
            return None;
        }
        return Some(AuthChallenge::Bearer {
            realm,
            service: params.get("service").cloned().filter(|s| !s.is_empty()),
            scope: params.get("scope").cloned().filter(|s| !s.is_empty()),
        });
    }

    if scheme.eq_ignore_ascii_case("basic") {
        let params = parse_auth_params(rest);
        return Some(AuthChallenge::Basic {
            realm: params.get("realm").cloned().filter(|s| !s.is_empty()),
        });
    }

    None
}

fn parse_auth_params(input: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        while i < len && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
            i += 1;
        }
        if i >= len {
            break;
        }

        let key_start = i;
        while i < len && bytes[i] != b'=' && bytes[i] != b',' {
            i += 1;
        }
        let key = input[key_start..i].trim().to_ascii_lowercase();
        if i >= len || bytes[i] != b'=' {
            continue;
        }
        i += 1; // skip '='

        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }

        let value = if i < len && bytes[i] == b'"' {
            i += 1;
            let mut val = String::new();
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 1;
                    val.push(bytes[i] as char);
                    i += 1;
                } else if bytes[i] == b'"' {
                    i += 1;
                    break;
                } else {
                    val.push(bytes[i] as char);
                    i += 1;
                }
            }
            val
        } else {
            let val_start = i;
            while i < len && bytes[i] != b',' {
                i += 1;
            }
            input[val_start..i].trim().to_string()
        };

        if !key.is_empty() {
            map.insert(key, value);
        }
    }

    map
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    token: Option<String>,
    access_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ManifestIndexDoc {
    #[serde(default)]
    manifests: Vec<ManifestDescriptorDoc>,
}

#[derive(Debug, Deserialize)]
struct ManifestDescriptorDoc {
    digest: Option<String>,
    platform: Option<ManifestPlatformDoc>,
    annotations: Option<HashMap<String, String>>,
}

#[derive(Debug, Deserialize)]
struct ManifestPlatformDoc {
    os: Option<String>,
    architecture: Option<String>,
    variant: Option<String>,
}

/// Pure-async OCI Distribution v2 client with bounded TTL digest cache.
#[derive(Debug, Clone)]
pub struct OciClient {
    http: Client,
    cache: Arc<StdMutex<DigestCache>>,
    scheme_override: Option<String>,
    concurrency: usize,
}

impl Default for OciClient {
    fn default() -> Self {
        Self::new()
    }
}

impl OciClient {
    /// Construct a production OCI client with 1024-entry / 5-minute digest cache
    /// and bounded concurrency of 6.
    pub fn new() -> Self {
        Self::with_config(
            DEFAULT_CACHE_MAX_ENTRIES,
            DEFAULT_CACHE_TTL,
            Duration::from_secs(25),
            DEFAULT_DETECT_CONCURRENCY,
            None,
        )
    }

    /// Construct a custom-configured OCI client (also used by tests with mock HTTP servers).
    pub fn with_config(
        max_cache_entries: usize,
        cache_ttl: Duration,
        request_timeout: Duration,
        concurrency: usize,
        scheme_override: Option<String>,
    ) -> Self {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(10).min(request_timeout))
            .timeout(request_timeout)
            .user_agent(format!("refit/{}", crate::ENGINE_VERSION))
            .build()
            .expect("reqwest client construction must succeed");

        Self {
            http,
            cache: Arc::new(StdMutex::new(DigestCache::new(max_cache_entries, cache_ttl))),
            scheme_override,
            concurrency: concurrency.max(1),
        }
    }

    fn base_url(&self, registry: &str) -> String {
        let scheme = self.scheme_override.as_deref().unwrap_or("https");
        format!("{scheme}://{registry}")
    }

    /// Resolve the remote manifest digest for `image_ref` without pulling layers.
    ///
    /// - Uses `HEAD /v2/<repo>/manifests/<tag>` with full OCI/Docker `Accept` headers.
    /// - Handles Bearer & Basic authentication challenges automatically.
    /// - When a multi-arch Manifest List / OCI Index is returned and none of
    ///   `local_digests` match the top-level digest, performs a single lightweight
    ///   `GET` to extract the host platform's child manifest digest.
    /// - Caches results keyed by `(registry, repository, tag, platform, sha256(auth))`.
    pub async fn fetch_remote_digest(
        &self,
        image_ref: &ImageRef,
        platform: &Platform,
        local_digests: &[String],
        auth: Option<&RegistryAuth>,
    ) -> std::result::Result<RemoteDigest, OciError> {
        if image_ref.is_digest_pinned() {
            return Ok(RemoteDigest {
                top_digest: image_ref.tag.clone(),
                platform_digest: None,
            });
        }

        let cache_key = DigestCacheKey {
            registry: image_ref.registry.clone(),
            repository: image_ref.repository.clone(),
            tag: image_ref.tag.clone(),
            platform: platform.cache_key(),
            auth_hash: auth_fingerprint(auth),
        };

        {
            let mut cache = self
                .cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(hit) = cache.get(&cache_key, Instant::now())
                && (!hit.child_unresolved || hit.digest.matches_any_local(local_digests))
            {
                return Ok(hit.digest);
            }
        }

        let cached = self
            .fetch_remote_digest_uncached(image_ref, platform, local_digests, auth)
            .await?;

        {
            let mut cache = self
                .cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            cache.insert(cache_key, cached.clone(), Instant::now());
        }

        Ok(cached.digest)
    }

    async fn fetch_remote_digest_uncached(
        &self,
        image_ref: &ImageRef,
        platform: &Platform,
        local_digests: &[String],
        auth: Option<&RegistryAuth>,
    ) -> std::result::Result<CachedRemoteDigest, OciError> {
        let manifest_url = format!(
            "{}/v2/{}/manifests/{}",
            self.base_url(&image_ref.registry),
            image_ref.repository,
            image_ref.tag
        );

        // 1. Send unauthenticated HEAD first to probe anonymous access or obtain
        //    the exact WWW-Authenticate challenge (Bearer realm/service/scope or Basic).
        let mut auth_header: Option<HeaderValue> = None;
        let mut response = self
            .send_manifest_request(reqwest::Method::HEAD, &manifest_url, None)
            .await?;

        if response.status() == StatusCode::UNAUTHORIZED {
            let challenge_raw = response
                .headers()
                .get(WWW_AUTHENTICATE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_string();

            let header = self
                .resolve_auth_header(&challenge_raw, image_ref, auth)
                .await?;
            auth_header = Some(header.clone());

            response = self
                .send_manifest_request(reqwest::Method::HEAD, &manifest_url, Some(&header))
                .await?;
        }

        // Some legacy private registries reject HEAD with 405; fall back to GET.
        if response.status() == StatusCode::METHOD_NOT_ALLOWED {
            let digest = self
                .fetch_manifest_via_get(&manifest_url, auth_header.as_ref(), platform)
                .await?;
            return Ok(CachedRemoteDigest {
                digest,
                child_unresolved: false,
            });
        }

        classify_status(response.status(), &manifest_url)?;

        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();

        let top_digest = extract_digest_header(response.headers());
        let Some(top_digest) = top_digest else {
            // Non-compliant registry omitted Docker-Content-Digest on HEAD; fall back to GET.
            debug!(url = %manifest_url, "HEAD 响应缺少 Docker-Content-Digest，降级执行 GET");
            let digest = self
                .fetch_manifest_via_get(&manifest_url, auth_header.as_ref(), platform)
                .await?;
            return Ok(CachedRemoteDigest {
                digest,
                child_unresolved: false,
            });
        };

        let is_multi_arch_index = is_index_media_type(&content_type);
        let top_matches_local = local_digests.iter().any(|d| d == &top_digest);

        let (platform_digest, child_unresolved) = if is_multi_arch_index && !top_matches_local {
            let child = self
                .resolve_platform_child_digest(&manifest_url, auth_header.as_ref(), platform)
                .await?;
            (child, false)
        } else {
            (None, is_multi_arch_index)
        };

        Ok(CachedRemoteDigest {
            digest: RemoteDigest {
                top_digest,
                platform_digest,
            },
            child_unresolved,
        })
    }

    async fn fetch_manifest_via_get(
        &self,
        manifest_url: &str,
        auth_header: Option<&HeaderValue>,
        platform: &Platform,
    ) -> std::result::Result<RemoteDigest, OciError> {
        let response = self
            .send_manifest_request(reqwest::Method::GET, manifest_url, auth_header)
            .await?;
        classify_status(response.status(), manifest_url)?;

        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let header_digest = extract_digest_header(response.headers());

        let body = response
            .bytes()
            .await
            .map_err(|e| classify_reqwest_error(e, manifest_url))?;

        let top_digest = header_digest.unwrap_or_else(|| {
            let mut hasher = Sha256::new();
            hasher.update(&body);
            format!("sha256:{}", hex::encode(hasher.finalize()))
        });

        let platform_digest = if is_index_media_type(&content_type) {
            select_platform_digest_from_index(&body, platform)
        } else {
            None
        };

        Ok(RemoteDigest {
            top_digest,
            platform_digest,
        })
    }

    async fn resolve_platform_child_digest(
        &self,
        manifest_url: &str,
        auth_header: Option<&HeaderValue>,
        platform: &Platform,
    ) -> std::result::Result<Option<String>, OciError> {
        let response = self
            .send_manifest_request(reqwest::Method::GET, manifest_url, auth_header)
            .await?;
        classify_status(response.status(), manifest_url)?;

        let body = response
            .bytes()
            .await
            .map_err(|e| classify_reqwest_error(e, manifest_url))?;

        Ok(select_platform_digest_from_index(&body, platform))
    }

    async fn send_manifest_request(
        &self,
        method: reqwest::Method,
        url: &str,
        auth_header: Option<&HeaderValue>,
    ) -> std::result::Result<reqwest::Response, OciError> {
        let mut req = self
            .http
            .request(method, url)
            .header(ACCEPT, MANIFEST_ACCEPT_HEADER);
        if let Some(auth) = auth_header {
            req = req.header(AUTHORIZATION, auth.clone());
        }
        req.send()
            .await
            .map_err(|e| classify_reqwest_error(e, url))
    }

    async fn resolve_auth_header(
        &self,
        www_authenticate: &str,
        image_ref: &ImageRef,
        auth: Option<&RegistryAuth>,
    ) -> std::result::Result<HeaderValue, OciError> {
        let Some(challenge) = parse_www_authenticate(www_authenticate) else {
            return Err(OciError::Unauthorized(format!(
                "仓库要求认证但未提供可解析的 WWW-Authenticate 头（{}）",
                image_ref.canonical_scope
            )));
        };

        match challenge {
            AuthChallenge::Bearer {
                realm,
                service,
                scope,
            } => {
                let effective_scope = scope
                    .or_else(|| Some(format!("repository:{}:pull", image_ref.repository)));
                let token = fetch_bearer_token(
                    &self.http,
                    &realm,
                    service.as_deref(),
                    effective_scope.as_deref(),
                    auth,
                )
                .await?;
                HeaderValue::from_str(&format!("Bearer {token}")).map_err(|e| {
                    OciError::Protocol(format!("Bearer Token 含非法 Header 字符: {e}"))
                })
            }
            AuthChallenge::Basic { .. } => {
                let Some(cred) = auth else {
                    return Err(OciError::Unauthorized(format!(
                        "私有仓库 {} 需要 Basic 凭据",
                        image_ref.registry
                    )));
                };
                encode_basic_auth_header(&cred.username, &cred.password)
            }
        }
    }

    /// Batch-detect remote digests with in-batch deduplication and bounded
    /// concurrency (`self.concurrency`, default 6).
    ///
    /// Multiple items requesting the same `(image_ref, auth_fingerprint)` share
    /// a single remote OCI network call.
    pub async fn detect_batch(
        &self,
        items: Vec<BatchDetectItem>,
        platform: &Platform,
    ) -> Vec<std::result::Result<RemoteDigest, OciError>> {
        if items.is_empty() {
            return Vec::new();
        }

        // Group identical `(canonical_scope, tag, auth_hash)` items so duplicates
        // in the same batch trigger only a single OCI call.
        let mut unique_jobs: Vec<(ImageRef, Option<RegistryAuth>, Vec<String>)> = Vec::new();
        let mut key_to_job_idx: HashMap<(String, String, String), usize> = HashMap::new();
        let mut item_to_job_idx: Vec<usize> = Vec::with_capacity(items.len());

        for item in items {
            let key = (
                item.image_ref.canonical_scope.clone(),
                item.image_ref.tag.clone(),
                auth_fingerprint(item.auth.as_ref()),
            );
            if let Some(&idx) = key_to_job_idx.get(&key) {
                // Keep only digests held by ALL merged items so we only skip
                // multi-arch child GET when every item matches `top_digest`.
                unique_jobs[idx]
                    .2
                    .retain(|d| item.local_digests.contains(d));
                item_to_job_idx.push(idx);
            } else {
                let idx = unique_jobs.len();
                key_to_job_idx.insert(key, idx);
                unique_jobs.push((item.image_ref, item.auth, item.local_digests));
                item_to_job_idx.push(idx);
            }
        }

        let job_count = unique_jobs.len();
        let mut job_results: Vec<Option<std::result::Result<RemoteDigest, OciError>>> =
            vec![None; job_count];

        let stream_results: Vec<(usize, std::result::Result<RemoteDigest, OciError>)> =
            stream::iter(unique_jobs.into_iter().enumerate())
                .map(|(idx, (image_ref, auth, local_digests))| {
                    let client = self.clone();
                    let platform = platform.clone();
                    async move {
                        let res = client
                            .fetch_remote_digest(&image_ref, &platform, &local_digests, auth.as_ref())
                            .await;
                        (idx, res)
                    }
                })
                .buffer_unordered(self.concurrency)
                .collect()
                .await;

        for (idx, res) in stream_results {
            job_results[idx] = Some(res);
        }

        item_to_job_idx
            .into_iter()
            .map(|idx| {
                job_results[idx]
                    .clone()
                    .unwrap_or_else(|| Err(OciError::Protocol("批处理状态缺失".into())))
            })
            .collect()
    }
}

/// Input item for [`OciClient::detect_batch`].
#[derive(Debug, Clone)]
pub struct BatchDetectItem {
    pub image_ref: ImageRef,
    pub local_digests: Vec<String>,
    pub auth: Option<RegistryAuth>,
}

fn is_index_media_type(content_type: &str) -> bool {
    let ct = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    ct == OCI_INDEX_MEDIA_TYPE || ct == DOCKER_MANIFEST_LIST_MEDIA_TYPE
}

fn extract_digest_header(headers: &HeaderMap) -> Option<String> {
    headers
        .get("docker-content-digest")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

fn select_platform_digest_from_index(body: &[u8], target: &Platform) -> Option<String> {
    let index: ManifestIndexDoc = serde_json::from_slice(body).ok()?;
    let mut fallback: Option<String> = None;

    for desc in index.manifests {
        let Some(digest) = desc.digest.filter(|d| !d.is_empty()) else {
            continue;
        };

        // Ignore BuildKit / OCI attestation manifests.
        if desc
            .annotations
            .as_ref()
            .and_then(|a| a.get("vnd.docker.reference.type"))
            .is_some_and(|v| v == "attestation-manifest")
        {
            continue;
        }

        let Some(p) = desc.platform else {
            continue;
        };
        let os = p.os.as_deref().unwrap_or_default();
        let arch = p.architecture.as_deref().unwrap_or_default();
        if os.eq_ignore_ascii_case("unknown") || arch.eq_ignore_ascii_case("unknown") {
            continue;
        }

        if !os.eq_ignore_ascii_case(&target.os) || !arch.eq_ignore_ascii_case(&target.arch) {
            continue;
        }

        let variant = p.variant.as_deref().filter(|v| !v.is_empty());
        let target_variant = target.variant.as_deref().filter(|v| !v.is_empty());

        if variant == target_variant {
            return Some(digest);
        }

        // `linux/arm64` frequently omits `"v8"` in manifest lists while Docker
        // reports `"v8"` (or vice versa). Treat them as compatible; also keep
        // the first matching `(os, arch)` entry as fallback when target has no variant.
        let arm64_v8_compat = target.arch.eq_ignore_ascii_case("arm64")
            && matches!(
                (variant, target_variant),
                (None, Some("v8")) | (Some("v8"), None)
            );
        if arm64_v8_compat || (target_variant.is_none() && fallback.is_none()) {
            fallback = Some(digest);
        }
    }

    fallback
}

fn encode_basic_auth_header(username: &str, password: &str) -> std::result::Result<HeaderValue, OciError> {
    let encoded = BASE64_STANDARD.encode(format!("{username}:{password}"));
    HeaderValue::from_str(&format!("Basic {encoded}"))
        .map_err(|e| OciError::Protocol(format!("Basic 认证头编码失败: {e}")))
}

async fn fetch_bearer_token(
    http: &Client,
    realm: &str,
    service: Option<&str>,
    scope: Option<&str>,
    auth: Option<&RegistryAuth>,
) -> std::result::Result<String, OciError> {
    let mut url = Url::parse(realm)
        .map_err(|e| OciError::Protocol(format!("无效的 Bearer realm URL `{realm}`: {e}")))?;

    {
        let existing_keys: Vec<String> = url.query_pairs().map(|(k, _)| k.into_owned()).collect();
        let mut pairs = url.query_pairs_mut();
        if let Some(svc) = service
            && !existing_keys.iter().any(|k| k == "service")
        {
            pairs.append_pair("service", svc);
        }
        if let Some(sc) = scope
            && !existing_keys.iter().any(|k| k == "scope")
        {
            pairs.append_pair("scope", sc);
        }
    }

    let mut req = http.get(url.clone());
    if let Some(cred) = auth
        && (!cred.username.is_empty() || !cred.password.is_empty())
    {
        req = req.basic_auth(&cred.username, Some(&cred.password));
    }

    let resp = req
        .send()
        .await
        .map_err(|e| classify_reqwest_error(e, url.as_str()))?;

    match resp.status() {
        StatusCode::OK => {
            let parsed: TokenResponse = resp.json().await.map_err(|e| {
                OciError::Protocol(format!("解析 Bearer Token 响应 JSON 失败: {e}"))
            })?;
            parsed
                .token
                .or(parsed.access_token)
                .filter(|t| !t.is_empty())
                .ok_or_else(|| OciError::Protocol("Bearer Token 响应缺少 token 字段".into()))
        }
        StatusCode::UNAUTHORIZED => Err(OciError::Unauthorized("凭据被 Token 服务拒绝 (401)".into())),
        StatusCode::FORBIDDEN => Err(OciError::Forbidden("凭据无权访问目标仓库 (403)".into())),
        StatusCode::TOO_MANY_REQUESTS => {
            Err(OciError::RateLimited("Token 服务触发速率限制 (429)".into()))
        }
        status if status.is_server_error() => Err(OciError::RegistryServer {
            status: status.as_u16(),
            detail: format!("Token 服务异常响应 HTTP {}", status.as_u16()),
        }),
        status => Err(OciError::Protocol(format!(
            "Token 服务返回非预期状态码 HTTP {}",
            status.as_u16()
        ))),
    }
}

fn classify_status(status: StatusCode, url: &str) -> std::result::Result<(), OciError> {
    if status.is_success() {
        return Ok(());
    }
    match status {
        StatusCode::UNAUTHORIZED => Err(OciError::Unauthorized(format!("访问 {url} 认证失败"))),
        StatusCode::FORBIDDEN => Err(OciError::Forbidden(format!("访问 {url} 权限不足"))),
        StatusCode::NOT_FOUND => Err(OciError::NotFound(format!("未找到资源 {url}"))),
        StatusCode::TOO_MANY_REQUESTS => Err(OciError::RateLimited(format!("访问 {url} 触发限流"))),
        s if s.is_server_error() => Err(OciError::RegistryServer {
            status: s.as_u16(),
            detail: format!("仓库返回 HTTP {}", s.as_u16()),
        }),
        s => Err(OciError::Protocol(format!(
            "仓库返回非预期状态码 HTTP {}",
            s.as_u16()
        ))),
    }
}

fn classify_reqwest_error(err: reqwest::Error, target: &str) -> OciError {
    if err.is_timeout() {
        OciError::Timeout(format!("请求 {target} 超时: {err}"))
    } else {
        OciError::Network(format!("请求 {target} 失败: {err}"))
    }
}

/// Probe `<registry>/v2/` to verify whether `(username, password)` is valid for `scope`.
///
/// Supports both Bearer and Basic `WWW-Authenticate` challenges. Explicitly
/// accepts `http://` prefixes in `scope` (for local/private insecure registries
/// and unit tests); defaults to `https://` when omitted.
pub async fn verify_credential(
    scope: &str,
    username: &str,
    password: &str,
) -> (CredentialVerifyStatus, String) {
    verify_credential_with_timeout(scope, username, password, Duration::from_secs(15)).await
}

pub(crate) async fn verify_credential_with_timeout(
    scope: &str,
    username: &str,
    password: &str,
    timeout: Duration,
) -> (CredentialVerifyStatus, String) {
    let trimmed = scope.trim();
    if trimmed.is_empty() {
        return (
            CredentialVerifyStatus::Invalid,
            "仓库作用域（scope）不能为空".to_string(),
        );
    }

    let (scheme, remainder) = if let Some(rest) = trimmed.strip_prefix("http://") {
        ("http", rest)
    } else if let Some(rest) = trimmed.strip_prefix("https://") {
        ("https", rest)
    } else {
        ("https", trimmed)
    };

    let remainder = remainder.trim_matches('/');
    if remainder.is_empty() {
        return (
            CredentialVerifyStatus::Invalid,
            "仓库作用域缺少主机名".to_string(),
        );
    }

    let (host_raw, repo_path) = match remainder.split_once('/') {
        Some((h, p)) => (h, Some(p.trim_matches('/'))),
        None => (remainder, None),
    };

    let host_lower = host_raw.to_ascii_lowercase();
    let registry_host = if is_docker_hub_host(&host_lower) {
        DOCKER_HUB_REGISTRY.to_string()
    } else {
        host_lower
    };

    let v2_url = format!("{scheme}://{registry_host}/v2/");

    let http = match Client::builder()
        .connect_timeout(Duration::from_secs(10).min(timeout))
        .timeout(timeout)
        .user_agent(format!("refit/{}", crate::ENGINE_VERSION))
        .build()
    {
        Ok(c) => c,
        Err(err) => {
            return (
                CredentialVerifyStatus::Unknown,
                format!("初始化 HTTP 客户端失败: {err}"),
            );
        }
    };

    let probe = match http.get(&v2_url).send().await {
        Ok(resp) => resp,
        Err(err) => {
            let reason = if err.is_timeout() {
                format!("连接仓库 {registry_host} 超时: {err}")
            } else {
                format!("无法连接仓库 {registry_host}: {err}")
            };
            return (CredentialVerifyStatus::Unknown, reason);
        }
    };

    match probe.status() {
        StatusCode::OK => {
            // Registry allows anonymous `/v2/`. If credentials were provided,
            // also probe with Basic auth to detect explicit rejection.
            if !username.is_empty() || !password.is_empty() {
                match http
                    .get(&v2_url)
                    .basic_auth(username, Some(password))
                    .send()
                    .await
                {
                    Ok(resp) if resp.status().is_success() => (
                        CredentialVerifyStatus::Valid,
                        format!("仓库 {registry_host} 校验通过（/v2/ 响应 200）"),
                    ),
                    Ok(resp)
                        if resp.status() == StatusCode::UNAUTHORIZED
                            || resp.status() == StatusCode::FORBIDDEN =>
                    {
                        (
                            CredentialVerifyStatus::Invalid,
                            format!("仓库 {registry_host} 拒绝提供的凭据（HTTP {}）", resp.status().as_u16()),
                        )
                    }
                    Ok(resp) => (
                        CredentialVerifyStatus::Unknown,
                        format!("仓库 {registry_host} 返回非预期状态 HTTP {}", resp.status().as_u16()),
                    ),
                    Err(err) => (
                        CredentialVerifyStatus::Unknown,
                        format!("校验仓库 {registry_host} 时通信失败: {err}"),
                    ),
                }
            } else {
                (
                    CredentialVerifyStatus::Valid,
                    format!("仓库 {registry_host} 允许匿名访问（/v2/ 响应 200）"),
                )
            }
        }
        StatusCode::UNAUTHORIZED => {
            let www_auth = probe
                .headers()
                .get(WWW_AUTHENTICATE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_string();

            let Some(challenge) = parse_www_authenticate(&www_auth) else {
                return (
                    CredentialVerifyStatus::Unknown,
                    format!("仓库 {registry_host} 返回 401，但缺少可识别的 WWW-Authenticate 头"),
                );
            };

            let cred = RegistryAuth {
                username: username.to_string(),
                password: password.to_string(),
            };

            match challenge {
                AuthChallenge::Bearer {
                    realm,
                    service,
                    scope: challenge_scope,
                } => {
                    let effective_scope = challenge_scope.or_else(|| {
                        repo_path
                            .filter(|p| !p.is_empty() && *p != "v1" && *p != "v2")
                            .map(|p| format!("repository:{p}:pull"))
                    });

                    let token = match fetch_bearer_token(
                        &http,
                        &realm,
                        service.as_deref(),
                        effective_scope.as_deref(),
                        Some(&cred),
                    )
                    .await
                    {
                        Ok(t) => t,
                        Err(OciError::Unauthorized(msg) | OciError::Forbidden(msg)) => {
                            return (CredentialVerifyStatus::Invalid, msg);
                        }
                        Err(err) => {
                            return (CredentialVerifyStatus::Unknown, err.to_string());
                        }
                    };

                    // Confirm token is accepted by `/v2/`.
                    match http.get(&v2_url).bearer_auth(&token).send().await {
                        Ok(resp) if resp.status().is_success() => (
                            CredentialVerifyStatus::Valid,
                            format!("Bearer 认证校验通过（{registry_host}）"),
                        ),
                        Ok(resp)
                            if resp.status() == StatusCode::UNAUTHORIZED
                                || resp.status() == StatusCode::FORBIDDEN =>
                        {
                            (
                                CredentialVerifyStatus::Invalid,
                                format!(
                                    "Bearer Token 被仓库 {registry_host} 拒绝（HTTP {}）",
                                    resp.status().as_u16()
                                ),
                            )
                        }
                        Ok(resp) => (
                            CredentialVerifyStatus::Unknown,
                            format!(
                                "仓库 {registry_host} 返回非预期状态 HTTP {}",
                                resp.status().as_u16()
                            ),
                        ),
                        Err(err) => (
                            CredentialVerifyStatus::Unknown,
                            format!("验证 Bearer Token 时通信失败: {err}"),
                        ),
                    }
                }
                AuthChallenge::Basic { .. } => {
                    match http
                        .get(&v2_url)
                        .basic_auth(username, Some(password))
                        .send()
                        .await
                    {
                        Ok(resp) if resp.status().is_success() => (
                            CredentialVerifyStatus::Valid,
                            format!("Basic 认证校验通过（{registry_host}）"),
                        ),
                        Ok(resp)
                            if resp.status() == StatusCode::UNAUTHORIZED
                                || resp.status() == StatusCode::FORBIDDEN =>
                        {
                            (
                                CredentialVerifyStatus::Invalid,
                                format!("Basic 认证被拒绝：用户名或密码无效（{registry_host}）"),
                            )
                        }
                        Ok(resp) => (
                            CredentialVerifyStatus::Unknown,
                            format!(
                                "仓库 {registry_host} 返回非预期状态 HTTP {}",
                                resp.status().as_u16()
                            ),
                        ),
                        Err(err) => (
                            CredentialVerifyStatus::Unknown,
                            format!("Basic 认证校验时通信失败: {err}"),
                        ),
                    }
                }
            }
        }
        StatusCode::FORBIDDEN => (
            CredentialVerifyStatus::Invalid,
            format!("仓库 {registry_host} 拒绝访问（403 Forbidden）"),
        ),
        status => (
            CredentialVerifyStatus::Unknown,
            format!("仓库 {registry_host} 返回 HTTP {}", status.as_u16()),
        ),
    }
}

/// Locate and parse inline credentials from `$DOCKER_CONFIG/config.json` or
/// `~/.docker/config.json`.
pub fn read_docker_config_credentials() -> Result<Vec<DockerConfigCredential>> {
    let config_path = resolve_docker_config_path()?;
    read_docker_config_credentials_from(&config_path)
}

fn resolve_docker_config_path() -> Result<PathBuf> {
    if let Ok(dir) = std::env::var("DOCKER_CONFIG")
        && !dir.trim().is_empty()
    {
        return Ok(PathBuf::from(dir).join("config.json"));
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.trim().is_empty()
    {
        return Ok(PathBuf::from(home).join(".docker").join("config.json"));
    }
    Err(anyhow!("无法确定 Docker 配置文件路径：未设置 DOCKER_CONFIG 或 HOME"))
}

/// Read and parse Docker credentials from an explicit `config.json` file path.
pub fn read_docker_config_credentials_from(path: &Path) -> Result<Vec<DockerConfigCredential>> {
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("读取 Docker 配置文件失败: {}", path.display()))?;
    parse_docker_config_json(&raw)
}

#[derive(Debug, Deserialize)]
struct DockerConfigFile {
    #[serde(default)]
    auths: HashMap<String, DockerConfigAuthEntry>,
}

#[derive(Debug, Deserialize)]
struct DockerConfigAuthEntry {
    auth: Option<String>,
    username: Option<String>,
    password: Option<String>,
}

/// Parse Docker `config.json` content into a list of [`DockerConfigCredential`].
///
/// Supports both Base64-encoded inline `auth` (`username:password`) and explicit
/// `username`/`password` fields. Entries backed only by an external credential
/// helper (empty `{}`) are skipped safely.
pub fn parse_docker_config_json(raw: &str) -> Result<Vec<DockerConfigCredential>> {
    let parsed: DockerConfigFile =
        serde_json::from_str(raw).context("解析 Docker config.json 失败")?;

    let mut creds = Vec::new();
    for (raw_scope, entry) in parsed.auths {
        let Some(scope) = normalize_scope_string(&raw_scope) else {
            continue;
        };

        let extracted = if let Some(b64) = entry.auth.as_deref().filter(|s| !s.trim().is_empty()) {
            let decoded = BASE64_STANDARD
                .decode(b64.trim())
                .with_context(|| format!("解码 `{raw_scope}` 的 Base64 auth 字段失败"))?;
            let text = String::from_utf8(decoded)
                .with_context(|| format!("`{raw_scope}` 的 auth 字段不是有效 UTF-8"))?;
            let (u, p) = text
                .split_once(':')
                .ok_or_else(|| anyhow!("`{raw_scope}` 的 auth 字段缺少 `:` 分隔符"))?;
            Some((u.to_string(), p.to_string()))
        } else if let (Some(u), Some(p)) = (entry.username, entry.password) {
            if u.is_empty() && p.is_empty() {
                None
            } else {
                Some((u, p))
            }
        } else {
            None
        };

        if let Some((username, password)) = extracted {
            creds.push(DockerConfigCredential {
                scope,
                username,
                password,
            });
        }
    }

    creds.sort_by(|a, b| a.scope.cmp(&b.scope));
    Ok(creds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn normalize_image_ref_all_variants() {
        let nginx = normalize_image_ref("nginx").unwrap();
        assert_eq!(nginx.registry, "registry-1.docker.io");
        assert_eq!(nginx.repository, "library/nginx");
        assert_eq!(nginx.tag, "latest");
        assert_eq!(nginx.canonical_scope, "docker.io/library/nginx");
        assert!(!nginx.is_digest_pinned());

        let official = normalize_image_ref("docker.io/nginx:1.27-alpine").unwrap();
        assert_eq!(official.registry, "registry-1.docker.io");
        assert_eq!(official.repository, "library/nginx");
        assert_eq!(official.tag, "1.27-alpine");
        assert_eq!(official.canonical_scope, "docker.io/library/nginx");

        let hub_user = normalize_image_ref("index.docker.io/myorg/api:v2").unwrap();
        assert_eq!(hub_user.registry, "registry-1.docker.io");
        assert_eq!(hub_user.repository, "myorg/api");
        assert_eq!(hub_user.tag, "v2");
        assert_eq!(hub_user.canonical_scope, "docker.io/myorg/api");

        let short_user = normalize_image_ref("myorg/api:v2").unwrap();
        assert_eq!(short_user, hub_user);

        let local_port = normalize_image_ref("localhost:5000/app:v1").unwrap();
        assert_eq!(local_port.registry, "localhost:5000");
        assert_eq!(local_port.repository, "app");
        assert_eq!(local_port.tag, "v1");
        assert_eq!(local_port.canonical_scope, "localhost:5000/app");

        let local_port_default_tag = normalize_image_ref("localhost:5000/team/app").unwrap();
        assert_eq!(local_port_default_tag.registry, "localhost:5000");
        assert_eq!(local_port_default_tag.repository, "team/app");
        assert_eq!(local_port_default_tag.tag, "latest");
        assert_eq!(
            local_port_default_tag.canonical_scope,
            "localhost:5000/team/app"
        );

        let pinned = normalize_image_ref("ghcr.io/org/app@sha256:deadbeef").unwrap();
        assert_eq!(pinned.registry, "ghcr.io");
        assert_eq!(pinned.repository, "org/app");
        assert_eq!(pinned.tag, "sha256:deadbeef");
        assert_eq!(pinned.canonical_scope, "ghcr.io/org/app");
        assert!(pinned.is_digest_pinned());

        let tag_and_pinned = normalize_image_ref("ghcr.io/org/app:v1@sha256:cafebabe").unwrap();
        assert_eq!(tag_and_pinned.repository, "org/app");
        assert_eq!(tag_and_pinned.tag, "sha256:cafebabe");
        assert!(tag_and_pinned.is_digest_pinned());

        assert!(normalize_image_ref("").is_err());
        assert!(normalize_image_ref("nginx:").is_err());
        assert!(normalize_image_ref("https://ghcr.io/org/app:v1").is_err());
        let bare_err = normalize_image_ref(
            "sha256:9f804a9d15bce6146873482f137139ba4e5bd70430b1005fd95b53a5c72806d8",
        )
        .unwrap_err();
        assert!(bare_err.to_string().contains("本地镜像 ID"));
    }

    #[test]
    fn match_registry_scope_respects_boundaries_and_longest_prefix() {
        let scopes = vec![
            "ghcr.io".to_string(),
            "ghcr.io/ab".to_string(),
            "ghcr.io/abc/app".to_string(),
            "https://index.docker.io/v1/".to_string(),
            "registry-1.docker.io/myorg".to_string(),
            "localhost:5000".to_string(),
        ];

        // Path boundary protection: `ghcr.io/ab` must NOT match `ghcr.io/abc/other`.
        assert_eq!(
            match_registry_scope(&scopes, "ghcr.io/abc/other:latest"),
            Some("ghcr.io")
        );
        // Exact + longest prefix wins.
        assert_eq!(
            match_registry_scope(&scopes, "ghcr.io/abc/app:v1"),
            Some("ghcr.io/abc/app")
        );
        assert_eq!(
            match_registry_scope(&scopes, "ghcr.io/ab/service:v2"),
            Some("ghcr.io/ab")
        );
        // Docker Hub domain normalization (`index.docker.io` / `docker.io` / `registry-1.docker.io`).
        assert_eq!(
            match_registry_scope(&scopes, "nginx:alpine"),
            Some("https://index.docker.io/v1/")
        );
        assert_eq!(
            match_registry_scope(&scopes, "myorg/backend:1.0"),
            Some("registry-1.docker.io/myorg")
        );
        assert_eq!(
            match_registry_scope(&scopes, "localhost:5000/demo:dev"),
            Some("localhost:5000")
        );
        assert_eq!(match_registry_scope(&scopes, "quay.io/org/app:v1"), None);
    }

    #[test]
    fn parse_docker_config_supports_inline_base64_and_plaintext() {
        let b64 = BASE64_STANDARD.encode("alice:p@ss:with:colon");
        let raw = format!(
            r#"{{
                "auths": {{
                    "https://index.docker.io/v1/": {{ "auth": "{b64}" }},
                    "ghcr.io/org": {{ "username": "bob", "password": "secret" }},
                    "quay.io": {{}}
                }}
            }}"#
        );

        let creds = parse_docker_config_json(&raw).unwrap();
        assert_eq!(creds.len(), 2);
        assert_eq!(creds[0].scope, "docker.io");
        assert_eq!(creds[0].username, "alice");
        assert_eq!(creds[0].password, "p@ss:with:colon");
        assert_eq!(creds[1].scope, "ghcr.io/org");
        assert_eq!(creds[1].username, "bob");
        assert_eq!(creds[1].password, "secret");

        // Debug representation must redact password.
        let dbg = format!("{:?}", creds[0]);
        assert!(!dbg.contains("p@ss:with:colon"));
        assert!(dbg.contains("[REDACTED]"));
    }

    #[test]
    fn digest_cache_enforces_ttl_and_capacity_eviction_and_hashes_auth() {
        let mut cache = DigestCache::new(2, Duration::from_secs(60));
        let t0 = Instant::now();

        let auth = RegistryAuth {
            username: "secret-user".into(),
            password: "super-secret-password".into(),
        };
        let fp = auth_fingerprint(Some(&auth));
        assert!(!fp.contains("secret-user"));
        assert!(!fp.contains("super-secret-password"));
        assert_eq!(fp.len(), 64); // SHA-256 hex

        let k1 = DigestCacheKey {
            registry: "ghcr.io".into(),
            repository: "a/1".into(),
            tag: "latest".into(),
            platform: "linux/amd64".into(),
            auth_hash: fp.clone(),
        };
        let k2 = DigestCacheKey {
            repository: "a/2".into(),
            ..k1.clone()
        };
        let k3 = DigestCacheKey {
            repository: "a/3".into(),
            ..k1.clone()
        };

        let d = |s: &str| CachedRemoteDigest {
            digest: RemoteDigest {
                top_digest: s.into(),
                platform_digest: None,
            },
            child_unresolved: false,
        };

        cache.insert(k1.clone(), d("sha256:1"), t0);
        cache.insert(k2.clone(), d("sha256:2"), t0);
        // Touch k1 so k2 becomes least-recently used.
        assert_eq!(cache.get(&k1, t0 + Duration::from_secs(10)), Some(d("sha256:1")));
        // Attempting to overwrite a resolved entry with a partial entry for the same top_digest must be ignored.
        cache.insert(
            k1.clone(),
            CachedRemoteDigest {
                digest: RemoteDigest {
                    top_digest: "sha256:1".into(),
                    platform_digest: None,
                },
                child_unresolved: true,
            },
            t0 + Duration::from_secs(10),
        );
        assert!(
            !cache
                .get(&k1, t0 + Duration::from_secs(10))
                .unwrap()
                .child_unresolved
        );
        // Inserting k3 evicts k2 (capacity = 2).
        cache.insert(k3.clone(), d("sha256:3"), t0 + Duration::from_secs(11));
        assert_eq!(cache.len(), 2);
        assert!(cache.get(&k2, t0 + Duration::from_secs(12)).is_none());
        assert!(cache.get(&k1, t0 + Duration::from_secs(12)).is_some());
        assert!(cache.get(&k3, t0 + Duration::from_secs(12)).is_some());

        // TTL expiry removes stale entries.
        assert!(cache.get(&k1, t0 + Duration::from_secs(61)).is_none());
    }

    #[test]
    fn www_authenticate_parser_handles_bearer_and_basic() {
        let bearer = parse_www_authenticate(
            r#"Bearer realm="https://auth.docker.io/token",service="registry.docker.io",scope="repository:library/nginx:pull""#,
        )
        .unwrap();
        assert_eq!(
            bearer,
            AuthChallenge::Bearer {
                realm: "https://auth.docker.io/token".into(),
                service: Some("registry.docker.io".into()),
                scope: Some("repository:library/nginx:pull".into()),
            }
        );

        let basic = parse_www_authenticate(r#"Basic realm="Private Harbor""#).unwrap();
        assert_eq!(
            basic,
            AuthChallenge::Basic {
                realm: Some("Private Harbor".into()),
            }
        );
    }

    /// Lightweight local HTTP mock server built on `tokio::net::TcpListener`
    /// for testing real OCI HTTP flows (HEAD/GET, Bearer/Basic, 401/500/timeout).
    async fn spawn_mock_http_server<F>(handler: F) -> String
    where
        F: Fn(String, String, HashMap<String, String>) -> (u16, Vec<(String, String)>, String, Duration)
            + Send
            + Sync
            + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let handler = Arc::clone(&handler);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let mut lines = req.lines();
                    let request_line = lines.next().unwrap_or_default();
                    let mut parts = request_line.split_whitespace();
                    let method = parts.next().unwrap_or("GET").to_string();
                    let path = parts.next().unwrap_or("/").to_string();

                    let mut headers = HashMap::new();
                    for line in lines {
                        if line.is_empty() {
                            break;
                        }
                        if let Some((k, v)) = line.split_once(':') {
                            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
                        }
                    }

                    let (status, resp_headers, body, delay) = handler(method.clone(), path, headers);
                    if !delay.is_zero() {
                        tokio::time::sleep(delay).await;
                    }

                    let reason = match status {
                        200 => "OK",
                        401 => "Unauthorized",
                        403 => "Forbidden",
                        404 => "Not Found",
                        500 => "Internal Server Error",
                        _ => "Status",
                    };

                    let mut out = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n",
                        body.len()
                    );
                    for (k, v) in resp_headers {
                        out.push_str(&format!("{k}: {v}\r\n"));
                    }
                    out.push_str("\r\n");
                    if method != "HEAD" {
                        out.push_str(&body);
                    }
                    let _ = socket.write_all(out.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });

        addr.to_string()
    }

    #[tokio::test]
    async fn oci_client_bearer_challenge_multi_arch_and_batch_dedup() {
        let head_hits = Arc::new(AtomicUsize::new(0));
        let head_hits_srv = Arc::clone(&head_hits);

        let expected_basic = format!("Basic {}", BASE64_STANDARD.encode("admin:topsecret"));
        let index_json = serde_json::json!({
            "schemaVersion": 2,
            "mediaType": OCI_INDEX_MEDIA_TYPE,
            "manifests": [
                {
                    "digest": "sha256:amd64child",
                    "platform": { "os": "linux", "architecture": "amd64" }
                },
                {
                    "digest": "sha256:arm64child",
                    "platform": { "os": "linux", "architecture": "arm64", "variant": "v8" }
                }
            ]
        })
        .to_string();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let addr_for_srv = addr.clone();

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let head_hits_srv = Arc::clone(&head_hits_srv);
                let expected_basic = expected_basic.clone();
                let index_json = index_json.clone();
                let addr_for_srv = addr_for_srv.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let mut lines = req.lines();
                    let first = lines.next().unwrap_or_default();
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("GET");
                    let path = parts.next().unwrap_or("/");
                    let mut headers = HashMap::new();
                    for l in lines {
                        if l.is_empty() {
                            break;
                        }
                        if let Some((k, v)) = l.split_once(':') {
                            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
                        }
                    }

                    let (status, resp_headers, body) = if path.starts_with("/token") {
                        if headers.get("authorization").map(String::as_str)
                            == Some(expected_basic.as_str())
                        {
                            (
                                200,
                                vec![("Content-Type", "application/json".to_string())],
                                r#"{"token":"tok-123"}"#.to_string(),
                            )
                        } else {
                            (401, vec![], String::new())
                        }
                    } else if path == "/v2/" {
                        if headers.get("authorization").map(String::as_str)
                            == Some("Bearer tok-123")
                        {
                            (200, vec![], "{}".to_string())
                        } else {
                            (
                                401,
                                vec![(
                                    "WWW-Authenticate",
                                    format!(
                                        r#"Bearer realm="http://{addr_for_srv}/token",service="mock-reg""#
                                    ),
                                )],
                                String::new(),
                            )
                        }
                    } else if path == "/v2/team/app/manifests/v1" {
                        if headers.get("authorization").map(String::as_str)
                            != Some("Bearer tok-123")
                        {
                            (
                                401,
                                vec![(
                                    "WWW-Authenticate",
                                    format!(
                                        r#"Bearer realm="http://{addr_for_srv}/token",service="mock-reg",scope="repository:team/app:pull""#
                                    ),
                                )],
                                String::new(),
                            )
                        } else if method == "HEAD" {
                            head_hits_srv.fetch_add(1, Ordering::SeqCst);
                            (
                                200,
                                vec![
                                    ("Content-Type", OCI_INDEX_MEDIA_TYPE.to_string()),
                                    ("Docker-Content-Digest", "sha256:topindex".to_string()),
                                ],
                                String::new(),
                            )
                        } else {
                            (
                                200,
                                vec![
                                    ("Content-Type", OCI_INDEX_MEDIA_TYPE.to_string()),
                                    ("Docker-Content-Digest", "sha256:topindex".to_string()),
                                ],
                                index_json,
                            )
                        }
                    } else {
                        (404, vec![], String::new())
                    };

                    let mut out = format!(
                        "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n",
                        body.len()
                    );
                    for (k, v) in resp_headers {
                        out.push_str(&format!("{k}: {v}\r\n"));
                    }
                    out.push_str("\r\n");
                    if method != "HEAD" {
                        out.push_str(&body);
                    }
                    let _ = socket.write_all(out.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });

        // 1. Verify credential valid & invalid branches via Bearer flow.
        let (ok_status, _) =
            verify_credential(&format!("http://{addr}/team/app"), "admin", "topsecret").await;
        assert_eq!(ok_status, CredentialVerifyStatus::Valid);

        let (bad_status, _) =
            verify_credential(&format!("http://{addr}/team/app"), "admin", "wrong").await;
        assert_eq!(bad_status, CredentialVerifyStatus::Invalid);

        // 2. Batch detection deduplicates identical image+auth and resolves arm64 child digest.
        let client = OciClient::with_config(
            16,
            Duration::from_secs(60),
            Duration::from_secs(5),
            4,
            Some("http".into()),
        );
        let img = normalize_image_ref(&format!("{addr}/team/app:v1")).unwrap();
        let auth = RegistryAuth {
            username: "admin".into(),
            password: "topsecret".into(),
        };
        let platform = Platform::new("linux", "arm64", Some("v8".into()));

        let batch = vec![
            BatchDetectItem {
                image_ref: img.clone(),
                local_digests: vec!["sha256:arm64child".into()],
                auth: Some(auth.clone()),
            },
            BatchDetectItem {
                image_ref: img.clone(),
                local_digests: vec!["sha256:olddigest".into()],
                auth: Some(auth.clone()),
            },
        ];

        let results = client.detect_batch(batch, &platform).await;
        assert_eq!(results.len(), 2);
        let r0 = results[0].as_ref().unwrap();
        assert_eq!(r0.top_digest, "sha256:topindex");
        assert_eq!(r0.platform_digest.as_deref(), Some("sha256:arm64child"));
        assert!(r0.matches_any_local(&["sha256:arm64child".into()]));
        assert!(!r0.matches_any_local(&["sha256:olddigest".into()]));
        // Deduplicated to a single authenticated HEAD call!
        assert_eq!(head_hits.load(Ordering::SeqCst), 1);

        // 3. Invalid credentials yield OciError::Unauthorized.
        let bad_auth = RegistryAuth {
            username: "admin".into(),
            password: "wrong".into(),
        };
        let err = client
            .fetch_remote_digest(&img, &platform, &[], Some(&bad_auth))
            .await
            .unwrap_err();
        assert!(matches!(err, OciError::Unauthorized(_)));
    }

    #[tokio::test]
    async fn oci_client_and_verify_handle_basic_500_and_timeout() {
        let expected_basic = format!("Basic {}", BASE64_STANDARD.encode("user:pass"));
        let addr = spawn_mock_http_server(move |_method, path, headers| {
            if path == "/v2/" {
                if headers.get("authorization").map(String::as_str)
                    == Some(expected_basic.as_str())
                {
                    (200, vec![], "{}".into(), Duration::ZERO)
                } else {
                    (
                        401,
                        vec![("WWW-Authenticate".into(), r#"Basic realm="test""#.into())],
                        String::new(),
                        Duration::ZERO,
                    )
                }
            } else if path == "/v2/basic/app/manifests/latest" {
                if headers.get("authorization").map(String::as_str)
                    == Some(expected_basic.as_str())
                {
                    (
                        200,
                        vec![
                            (
                                "Content-Type".into(),
                                "application/vnd.docker.distribution.manifest.v2+json".into(),
                            ),
                            ("Docker-Content-Digest".into(), "sha256:basicdigest".into()),
                        ],
                        String::new(),
                        Duration::ZERO,
                    )
                } else {
                    (
                        401,
                        vec![("WWW-Authenticate".into(), r#"Basic realm="test""#.into())],
                        String::new(),
                        Duration::ZERO,
                    )
                }
            } else if path == "/v2/err/boom/manifests/latest" {
                (500, vec![], "internal failure".into(), Duration::ZERO)
            } else if path == "/v2/slow/app/manifests/latest" {
                (
                    200,
                    vec![("Docker-Content-Digest".into(), "sha256:slow".into())],
                    String::new(),
                    Duration::from_millis(600),
                )
            } else {
                (404, vec![], String::new(), Duration::ZERO)
            }
        })
        .await;

        // Basic credential verification
        let (st_ok, _) = verify_credential(&format!("http://{addr}"), "user", "pass").await;
        assert_eq!(st_ok, CredentialVerifyStatus::Valid);

        let (st_bad, _) = verify_credential(&format!("http://{addr}"), "user", "nope").await;
        assert_eq!(st_bad, CredentialVerifyStatus::Invalid);

        let client = OciClient::with_config(
            16,
            Duration::from_secs(60),
            Duration::from_millis(200),
            4,
            Some("http".into()),
        );
        let platform = Platform::new("linux", "amd64", None);

        // Basic manifest digest fetch
        let img_ok = normalize_image_ref(&format!("{addr}/basic/app:latest")).unwrap();
        let auth = RegistryAuth {
            username: "user".into(),
            password: "pass".into(),
        };
        let digest = client
            .fetch_remote_digest(&img_ok, &platform, &[], Some(&auth))
            .await
            .unwrap();
        assert_eq!(digest.top_digest, "sha256:basicdigest");

        // 500 RegistryServer error classification
        let img_500 = normalize_image_ref(&format!("{addr}/err/boom:latest")).unwrap();
        let err_500 = client
            .fetch_remote_digest(&img_500, &platform, &[], None)
            .await
            .unwrap_err();
        assert!(matches!(err_500, OciError::RegistryServer { status: 500, .. }));

        // Timeout error classification
        let img_slow = normalize_image_ref(&format!("{addr}/slow/app:latest")).unwrap();
        let err_timeout = client
            .fetch_remote_digest(&img_slow, &platform, &[], None)
            .await
            .unwrap_err();
        assert!(matches!(err_timeout, OciError::Timeout(_)));

        // Verify detect_batch preserves exact OciError variants without duplicating error prefixes.
        let batch_errs = client
            .detect_batch(
                vec![
                    BatchDetectItem {
                        image_ref: img_ok.clone(),
                        local_digests: vec![],
                        auth: None,
                    },
                    BatchDetectItem {
                        image_ref: img_500.clone(),
                        local_digests: vec![],
                        auth: None,
                    },
                    BatchDetectItem {
                        image_ref: img_slow.clone(),
                        local_digests: vec![],
                        auth: None,
                    },
                ],
                &platform,
            )
            .await;
        assert_eq!(batch_errs.len(), 3);

        let unauth_msg = batch_errs[0].as_ref().unwrap_err().to_string();
        assert_eq!(
            unauth_msg.matches("仓库认证失败 (401 Unauthorized):").count(),
            1,
            "unexpected duplicated 401 prefix: {unauth_msg}"
        );

        let srv_msg = batch_errs[1].as_ref().unwrap_err().to_string();
        assert_eq!(
            srv_msg.matches("仓库服务端错误 (500):").count(),
            1,
            "unexpected duplicated 500 prefix: {srv_msg}"
        );

        let timeout_msg = batch_errs[2].as_ref().unwrap_err().to_string();
        assert_eq!(
            timeout_msg.matches("仓库请求超时:").count(),
            1,
            "unexpected duplicated timeout prefix: {timeout_msg}"
        );
    }

    #[tokio::test]
    async fn oci_client_handles_405_missing_digest_403_404_429_and_docker_config_io() {
        let body_bytes = r#"{"schemaVersion":2}"#.to_string();
        let mut hasher = Sha256::new();
        hasher.update(body_bytes.as_bytes());
        let expected_computed = format!("sha256:{}", hex::encode(hasher.finalize()));

        let body_for_srv = body_bytes.clone();
        let addr = spawn_mock_http_server(move |method, path, _headers| {
            if path == "/v2/nohead/app/manifests/v1" {
                if method == "HEAD" {
                    (405, vec![], String::new(), Duration::ZERO)
                } else {
                    (
                        200,
                        vec![("Docker-Content-Digest".into(), "sha256:fromget".into())],
                        body_for_srv.clone(),
                        Duration::ZERO,
                    )
                }
            } else if path == "/v2/nodigest/app/manifests/v1" {
                if method == "HEAD" {
                    (200, vec![], String::new(), Duration::ZERO)
                } else {
                    (200, vec![], body_for_srv.clone(), Duration::ZERO)
                }
            } else if path == "/v2/denied/app/manifests/v1" {
                (403, vec![], String::new(), Duration::ZERO)
            } else if path == "/v2/limited/app/manifests/v1" {
                (429, vec![], String::new(), Duration::ZERO)
            } else {
                (404, vec![], String::new(), Duration::ZERO)
            }
        })
        .await;

        let client = OciClient::with_config(
            16,
            Duration::from_secs(60),
            Duration::from_secs(3),
            4,
            Some("http".into()),
        );
        let platform = Platform::new("linux", "amd64", None);

        // 405 HEAD -> GET fallback
        let img_405 = normalize_image_ref(&format!("{addr}/nohead/app:v1")).unwrap();
        let d_405 = client
            .fetch_remote_digest(&img_405, &platform, &[], None)
            .await
            .unwrap();
        assert_eq!(d_405.top_digest, "sha256:fromget");

        // Missing Docker-Content-Digest header -> GET + SHA-256 fallback
        let img_nodig = normalize_image_ref(&format!("{addr}/nodigest/app:v1")).unwrap();
        let d_nodig = client
            .fetch_remote_digest(&img_nodig, &platform, &[], None)
            .await
            .unwrap();
        assert_eq!(d_nodig.top_digest, expected_computed);

        // 403 / 404 / 429 error classification
        let img_403 = normalize_image_ref(&format!("{addr}/denied/app:v1")).unwrap();
        assert!(matches!(
            client.fetch_remote_digest(&img_403, &platform, &[], None).await,
            Err(OciError::Forbidden(_))
        ));

        let img_429 = normalize_image_ref(&format!("{addr}/limited/app:v1")).unwrap();
        assert!(matches!(
            client.fetch_remote_digest(&img_429, &platform, &[], None).await,
            Err(OciError::RateLimited(_))
        ));

        let img_404 = normalize_image_ref(&format!("{addr}/missing/app:v1")).unwrap();
        assert!(matches!(
            client.fetch_remote_digest(&img_404, &platform, &[], None).await,
            Err(OciError::NotFound(_))
        ));

        // Reading missing docker config file surfaces an error (never swallowed).
        let missing = std::env::temp_dir().join("refit-nonexistent-docker-config-test.json");
        assert!(read_docker_config_credentials_from(&missing).is_err());

        // Reading real temp file succeeds.
        let tmp = std::env::temp_dir().join(format!(
            "refit-docker-config-{}.json",
            uuid::Uuid::new_v4().simple()
        ));
        let b64 = BASE64_STANDARD.encode("tester:tok123");
        std::fs::write(
            &tmp,
            format!(r#"{{"auths":{{"ghcr.io":{{"auth":"{b64}"}}}}}}"#),
        )
        .unwrap();
        let loaded = read_docker_config_credentials_from(&tmp).unwrap();
        let _ = std::fs::remove_file(&tmp);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].scope, "ghcr.io");
        assert_eq!(loaded[0].username, "tester");
        assert_eq!(loaded[0].password, "tok123");
    }
}
