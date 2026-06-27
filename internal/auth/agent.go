// Agent enrollment tokens and multi-user creation (P2/P4).
package auth

import (
	"crypto/rand"
	"crypto/subtle"
	"encoding/hex"

	"github.com/xxllllll/dockerdog/internal/store"
	"golang.org/x/crypto/bcrypt"
)

// CreateUser creates a new user with the given role (admin only, P4). The
// password is bcrypt-hashed. role must be a valid store.Role*.
func (s *Service) CreateUser(username, password, role string) (*store.User, error) {
	if !store.IsValidRole(role) {
		role = store.RoleViewer
	}
	if len(password) < 8 {
		return nil, ErrPasswordTooShort
	}
	hash, err := bcrypt.GenerateFromPassword([]byte(password), bcrypt.DefaultCost)
	if err != nil {
		return nil, err
	}
	return s.store.CreateUser(username, string(hash), role)
}

// NewAgentToken mints a random agent enrollment token. It returns the plaintext
// token (shown once to the operator, embedded in the agent's config) and its
// bcrypt hash (persisted on the Host row). The plaintext is never stored.
func (s *Service) NewAgentToken() (token, hash string, err error) {
	b := make([]byte, 32)
	if _, err = rand.Read(b); err != nil {
		return "", "", err
	}
	token = "ddagent_" + hex.EncodeToString(b)
	h, err := bcrypt.GenerateFromPassword([]byte(token), bcrypt.DefaultCost)
	if err != nil {
		return "", "", err
	}
	return token, string(h), nil
}

// CheckAgentToken reports whether a presented agent token matches the stored
// bcrypt hash. Uses bcrypt's constant-time compare.
func CheckAgentToken(presented, hash string) bool {
	if presented == "" || hash == "" {
		return false
	}
	return bcrypt.CompareHashAndPassword([]byte(hash), []byte(presented)) == nil
}

// ConstantTimeEqual compares two short secrets in constant time.
func ConstantTimeEqual(a, b string) bool {
	return subtle.ConstantTimeCompare([]byte(a), []byte(b)) == 1
}
