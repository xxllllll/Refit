// Package secrets provides authenticated symmetric encryption for sensitive
// values stored at rest (P4: private-registry passwords). The key is derived
// from the DOCKERDOG_SECRET environment variable via SHA-256, so the same
// secret across restarts can decrypt previously stored values. When no secret
// is configured a process-random key is used: values still encrypt/decrypt
// within a run, but do NOT survive a restart — the control plane warns about
// this so operators set a stable secret in production.
package secrets

import (
	"crypto/aes"
	"crypto/cipher"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"errors"
	"fmt"
	"io"
)

// Box encrypts and decrypts short secret strings with AES-256-GCM.
type Box struct {
	gcm       cipher.AEAD
	ephemeral bool // true when the key is process-random (no stable secret set)
}

// New builds a Box from the given secret. An empty secret yields a process-
// random key (ephemeral=true) so the caller can warn the operator.
func New(secret string) (*Box, error) {
	var key [32]byte
	ephemeral := false
	if secret == "" {
		if _, err := io.ReadFull(rand.Reader, key[:]); err != nil {
			return nil, fmt.Errorf("generate ephemeral key: %w", err)
		}
		ephemeral = true
	} else {
		key = sha256.Sum256([]byte(secret))
	}
	block, err := aes.NewCipher(key[:])
	if err != nil {
		return nil, err
	}
	gcm, err := cipher.NewGCM(block)
	if err != nil {
		return nil, err
	}
	return &Box{gcm: gcm, ephemeral: ephemeral}, nil
}

// Ephemeral reports whether this Box uses a process-random key (secrets won't
// survive a restart).
func (b *Box) Ephemeral() bool { return b.ephemeral }

// Encrypt returns base64(nonce | ciphertext) for the plaintext.
func (b *Box) Encrypt(plaintext string) (string, error) {
	nonce := make([]byte, b.gcm.NonceSize())
	if _, err := io.ReadFull(rand.Reader, nonce); err != nil {
		return "", err
	}
	ct := b.gcm.Seal(nonce, nonce, []byte(plaintext), nil)
	return base64.StdEncoding.EncodeToString(ct), nil
}

// Decrypt reverses Encrypt. Returns an error if the data is malformed or the
// key/secret differs from the one used to encrypt (e.g. secret changed).
func (b *Box) Decrypt(encoded string) (string, error) {
	raw, err := base64.StdEncoding.DecodeString(encoded)
	if err != nil {
		return "", err
	}
	ns := b.gcm.NonceSize()
	if len(raw) < ns {
		return "", errors.New("ciphertext too short")
	}
	nonce, ct := raw[:ns], raw[ns:]
	pt, err := b.gcm.Open(nil, nonce, ct, nil)
	if err != nil {
		return "", fmt.Errorf("decrypt failed (wrong DOCKERDOG_SECRET?): %w", err)
	}
	return string(pt), nil
}
