//! Master key management, ChaCha20-Poly1305 AEAD encryption, constant-time token
//! hashing/comparison, and Webhook HMAC-SHA256 signing.

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use hmac::{Hmac, Mac};
use rand::RngCore;
use rand::rngs::OsRng;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tracing::warn;
use uuid::Uuid;

const MASTER_KEY_FILE: &str = "master.key";
const ENC_V1_PREFIX: &str = "enc:v1:";
const NONCE_LEN: usize = 12;
const KEY_LEN: usize = 32;

type HmacSha256 = Hmac<Sha256>;

/// 32-byte symmetric master key used for AEAD encryption of stored secrets.
#[derive(Clone)]
pub struct MasterKey {
    bytes: [u8; KEY_LEN],
}

impl fmt::Debug for MasterKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MasterKey")
            .field("bytes", &"[REDACTED]")
            .finish()
    }
}

impl MasterKey {
    /// Construct directly from raw 32 bytes (primarily for unit tests).
    pub fn from_bytes(bytes: [u8; KEY_LEN]) -> Self {
        Self { bytes }
    }

    /// Load master key with priority:
    /// 1. `REFIT_MASTER_KEY` environment value (32-byte hex, 32-byte base64, or SHA-256 derived).
    /// 2. `<data_dir>/master.key` on disk.
    /// 3. Generate a fresh 32-byte CSPRNG key and atomically persist to `<data_dir>/master.key` with mode `0600`.
    pub fn load_or_init(env_key: Option<&str>, data_dir: &Path) -> Result<Self> {
        if let Some(raw) = env_key.map(str::trim).filter(|v| !v.is_empty()) {
            return Ok(Self {
                bytes: parse_or_derive_env_key(raw),
            });
        }

        fs::create_dir_all(data_dir)
            .with_context(|| format!("failed to create data directory {}", data_dir.display()))?;

        let key_path = data_dir.join(MASTER_KEY_FILE);
        if key_path.exists() {
            return Self::load_from_file(&key_path);
        }

        let mut bytes = [0u8; KEY_LEN];
        OsRng.fill_bytes(&mut bytes);
        write_key_atomically(&key_path, &bytes)?;

        Ok(Self { bytes })
    }

    fn load_from_file(path: &Path) -> Result<Self> {
        tighten_permissions_if_needed(path);

        let raw = fs::read(path)
            .with_context(|| format!("failed to read master key from {}", path.display()))?;

        if raw.len() == KEY_LEN {
            let mut bytes = [0u8; KEY_LEN];
            bytes.copy_from_slice(&raw);
            return Ok(Self { bytes });
        }

        if let Ok(text) = std::str::from_utf8(&raw) {
            let trimmed = text.trim();
            if let Some(decoded) = try_decode_exact_32_bytes(trimmed) {
                return Ok(Self { bytes: decoded });
            }
        }

        bail!(
            "invalid master key file {} (expected 32 raw bytes, 64-char hex, or 32-byte base64)",
            path.display()
        );
    }

    /// Encrypt plaintext with ChaCha20-Poly1305 AEAD and optional associated data (AAD).
    /// Returns `(ciphertext, nonce_12_bytes)`.
    pub fn encrypt(&self, plaintext: &[u8], aad: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
        let cipher = ChaCha20Poly1305::new(Key::from_slice(&self.bytes));
        let mut nonce_bytes = [0u8; NONCE_LEN];
        OsRng.fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);

        let ciphertext = cipher
            .encrypt(
                nonce,
                Payload {
                    msg: plaintext,
                    aad,
                },
            )
            .map_err(|_| anyhow!("AEAD encryption failed"))?;

        Ok((ciphertext, nonce_bytes.to_vec()))
    }

    /// Decrypt ChaCha20-Poly1305 ciphertext with nonce and matching associated data (AAD).
    pub fn decrypt(&self, ciphertext: &[u8], nonce: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
        if nonce.len() != NONCE_LEN {
            bail!(
                "invalid AEAD nonce length: expected {NONCE_LEN}, got {}",
                nonce.len()
            );
        }

        let cipher = ChaCha20Poly1305::new(Key::from_slice(&self.bytes));
        cipher
            .decrypt(
                Nonce::from_slice(nonce),
                Payload {
                    msg: ciphertext,
                    aad,
                },
            )
            .map_err(|_| anyhow!("AEAD decryption failed: authentication tag mismatch"))
    }

    /// Encrypt a UTF-8 string into the portable `enc:v1:<base64(nonce || ciphertext)>` format.
    pub fn encrypt_string(&self, plaintext: &str, aad: &str) -> Result<String> {
        let (ciphertext, nonce) = self.encrypt(plaintext.as_bytes(), aad.as_bytes())?;
        let mut combined = Vec::with_capacity(NONCE_LEN + ciphertext.len());
        combined.extend_from_slice(&nonce);
        combined.extend_from_slice(&ciphertext);
        Ok(format!("{ENC_V1_PREFIX}{}", STANDARD.encode(combined)))
    }

    /// Decrypt an `enc:v1:...` string encrypted with [`Self::encrypt_string`].
    pub fn decrypt_string(&self, encoded: &str, aad: &str) -> Result<String> {
        let b64 = encoded
            .strip_prefix(ENC_V1_PREFIX)
            .ok_or_else(|| anyhow!("missing `{ENC_V1_PREFIX}` prefix on encrypted setting"))?;
        let combined = STANDARD
            .decode(b64)
            .context("invalid base64 payload in encrypted setting")?;
        if combined.len() <= NONCE_LEN {
            bail!("encrypted setting payload is truncated");
        }
        let (nonce, ciphertext) = combined.split_at(NONCE_LEN);
        let plain = self.decrypt(ciphertext, nonce, aad.as_bytes())?;
        String::from_utf8(plain).context("decrypted setting is not valid UTF-8")
    }

    /// Returns whether a stored string value carries the `enc:v1:` envelope.
    pub fn is_encrypted_string(value: &str) -> bool {
        value.starts_with(ENC_V1_PREFIX)
    }
}

fn try_decode_exact_32_bytes(raw: &str) -> Option<[u8; KEY_LEN]> {
    if raw.len() == KEY_LEN * 2
        && let Ok(decoded) = hex::decode(raw)
        && decoded.len() == KEY_LEN
    {
        let mut out = [0u8; KEY_LEN];
        out.copy_from_slice(&decoded);
        return Some(out);
    }

    for engine in [&STANDARD, &URL_SAFE, &URL_SAFE_NO_PAD] {
        if let Ok(decoded) = engine.decode(raw)
            && decoded.len() == KEY_LEN
        {
            let mut out = [0u8; KEY_LEN];
            out.copy_from_slice(&decoded);
            return Some(out);
        }
    }

    None
}

fn parse_or_derive_env_key(raw: &str) -> [u8; KEY_LEN] {
    if let Some(exact) = try_decode_exact_32_bytes(raw) {
        return exact;
    }

    let digest = Sha256::digest(raw.as_bytes());
    let mut out = [0u8; KEY_LEN];
    out.copy_from_slice(&digest);
    out
}

fn write_key_atomically(path: &Path, key: &[u8; KEY_LEN]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("master key path has no parent directory"))?;
    let tmp_path = parent.join(format!(".master.key.tmp.{}", Uuid::new_v4()));

    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let write_res = (|| -> Result<()> {
        let mut file = opts
            .open(&tmp_path)
            .with_context(|| format!("failed to create temp key file {}", tmp_path.display()))?;
        file.write_all(key)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err).with_context(|| {
            format!(
                "failed to atomically move {} to {}",
                tmp_path.display(),
                path.display()
            )
        });
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }

    Ok(())
}

#[cfg(unix)]
fn tighten_permissions_if_needed(path: &Path) {
    use std::os::unix::fs::PermissionsExt;

    if let Ok(meta) = fs::metadata(path) {
        let mode = meta.permissions().mode() & 0o777;
        if mode != 0o600 {
            warn!(
                path = %path.display(),
                mode = format!("{mode:o}"),
                "master.key permissions are looser than 0600; tightening"
            );
            if let Err(err) = fs::set_permissions(path, fs::Permissions::from_mode(0o600)) {
                warn!(path = %path.display(), error = %err, "failed to tighten master.key permissions");
            }
        }
    }
}

#[cfg(not(unix))]
fn tighten_permissions_if_needed(_path: &Path) {}

/// Generate a cryptographically secure URL-safe random token (`num_bytes` entropy).
pub fn generate_random_token(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes];
    OsRng.fill_bytes(&mut buf);
    URL_SAFE_NO_PAD.encode(buf)
}

/// Compute lowercase hex SHA-256 digest of a UTF-8 string.
pub fn sha256_hex(input: &str) -> String {
    hex::encode(Sha256::digest(input.as_bytes()))
}

/// Constant-time comparison for equal-length secrets/digests (returns `false` if lengths differ).
pub fn constant_time_eq_str(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    bool::from(ab.ct_eq(bb))
}

/// Compute lowercase hex HMAC-SHA256 signature.
pub fn hmac_sha256_hex(secret: &str, payload: &[u8]) -> Result<String> {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(secret.as_bytes())
        .map_err(|_| anyhow!("invalid HMAC key"))?;
    mac.update(payload);
    Ok(hex::encode(mac.finalize().into_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDirGuard(std::path::PathBuf);
    impl TempDirGuard {
        fn new(label: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("refit-{label}-{}", Uuid::new_v4()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn generates_0600_key_file_and_persists_across_reloads() {
        let dir = TempDirGuard::new("crypto-key");
        let k1 = MasterKey::load_or_init(None, &dir.0).expect("generate key");
        let key_path = dir.0.join(MASTER_KEY_FILE);
        assert!(key_path.exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&key_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "master.key must be 0600");
        }

        let (ct, nonce) = k1.encrypt(b"super-secret-password", b"ghcr.io").unwrap();

        // Reload from disk and verify ciphertext decrypts cleanly.
        let k2 = MasterKey::load_or_init(None, &dir.0).expect("reload key");
        let pt = k2.decrypt(&ct, &nonce, b"ghcr.io").unwrap();
        assert_eq!(pt, b"super-secret-password");
    }

    #[test]
    fn env_key_supports_hex_base64_and_passphrase_derivation() {
        let dir = TempDirGuard::new("crypto-env");
        let hex_key = "0123456789abcdef".repeat(4);
        let k_hex = MasterKey::load_or_init(Some(&hex_key), &dir.0).unwrap();
        assert!(!dir.0.join(MASTER_KEY_FILE).exists());

        let raw_bytes = hex::decode(&hex_key).unwrap();
        let b64_key = STANDARD.encode(&raw_bytes);
        let k_b64 = MasterKey::load_or_init(Some(&b64_key), &dir.0).unwrap();

        let (ct, nonce) = k_hex.encrypt(b"hello", b"aad").unwrap();
        assert_eq!(k_b64.decrypt(&ct, &nonce, b"aad").unwrap(), b"hello");

        let k_pass = MasterKey::load_or_init(Some("my-human-passphrase"), &dir.0).unwrap();
        let enc = k_pass.encrypt_string("token-123", "notifications.config").unwrap();
        assert!(MasterKey::is_encrypted_string(&enc));
        assert_eq!(
            k_pass.decrypt_string(&enc, "notifications.config").unwrap(),
            "token-123"
        );
    }

    #[test]
    fn aead_rejects_tampered_ciphertext_nonce_and_wrong_aad() {
        let key = MasterKey::from_bytes([7u8; 32]);
        let (mut ct, nonce) = key.encrypt(b"registry-pat", b"ghcr.io/org").unwrap();

        // Wrong AAD must fail (prevents cross-row ciphertext transplant).
        assert!(key.decrypt(&ct, &nonce, b"docker.io").is_err());

        // Tampered ciphertext byte must fail.
        ct[0] ^= 0xff;
        assert!(key.decrypt(&ct, &nonce, b"ghcr.io/org").is_err());

        // Invalid nonce length must fail.
        assert!(key.decrypt(&ct, &[0u8; 4], b"ghcr.io/org").is_err());
    }

    #[test]
    fn sha256_constant_time_and_hmac_work() {
        let h1 = sha256_hex("agent-token-xyz");
        let h2 = sha256_hex("agent-token-xyz");
        let h3 = sha256_hex("agent-token-other");
        assert!(constant_time_eq_str(&h1, &h2));
        assert!(!constant_time_eq_str(&h1, &h3));
        assert!(!constant_time_eq_str(&h1, "short"));

        let sig = hmac_sha256_hex("webhook-secret", br#"{"event":"update"}"#).unwrap();
        assert_eq!(sig.len(), 64);
        assert_eq!(
            sig,
            hmac_sha256_hex("webhook-secret", br#"{"event":"update"}"#).unwrap()
        );
        assert_ne!(
            sig,
            hmac_sha256_hex("other-secret", br#"{"event":"update"}"#).unwrap()
        );
    }
}
