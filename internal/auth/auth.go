// Package auth implements DockerDog's single-user authentication: bcrypt
// password verification, opaque server-side sessions stored in the DB, an
// httpOnly session cookie, and a middleware that guards every non-login route.
//
// Auth is mandatory and has no disable switch (prd M5). The Service is written
// so multi-user/RBAC (P4) is an additive change: it already keys sessions by
// user ID and looks users up by name.
package auth

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"errors"
	"net/http"
	"strings"
	"time"

	"github.com/xxllllll/dockerdog/internal/store"
	"golang.org/x/crypto/bcrypt"
)

// CookieName is the session cookie key.
const CookieName = "dockerdog_session"

// sessionTTL is how long a login stays valid.
const sessionTTL = 7 * 24 * time.Hour

// ctxKey is the private type for context values set by Middleware.
type ctxKey int

const userCtxKey ctxKey = iota

// ErrInvalidCredentials is returned when username/password don't match.
var ErrInvalidCredentials = errors.New("invalid credentials")

// ErrPasswordTooShort is returned when a new password is under the minimum length.
var ErrPasswordTooShort = errors.New("password must be at least 8 characters")

// Service holds auth logic over the store.
type Service struct {
	store  *store.Store
	secure bool // set Secure flag on cookie (true behind HTTPS)
}

// NewService builds an auth Service. secureCookie should be true when the
// control plane is served over HTTPS so the session cookie gets the Secure flag.
func NewService(st *store.Store, secureCookie bool) *Service {
	return &Service{store: st, secure: secureCookie}
}

// EnsureAdmin seeds the single admin user on first run from the given password
// (typically DOCKERDOG_ADMIN_PASSWORD). If any user already exists it is a
// no-op, so restarts and password changes are not clobbered by the env var.
// Returns the username of the admin that exists/was created.
func (s *Service) EnsureAdmin(username, password string) (string, error) {
	if username == "" {
		username = "admin"
	}
	n, err := s.store.CountUsers()
	if err != nil {
		return "", err
	}
	if n > 0 {
		return "", nil // already initialised; ignore env password
	}
	if password == "" {
		return "", errors.New("no users exist and no admin password provided (set DOCKERDOG_ADMIN_PASSWORD)")
	}
	hash, err := bcrypt.GenerateFromPassword([]byte(password), bcrypt.DefaultCost)
	if err != nil {
		return "", err
	}
	if _, err := s.store.CreateUser(username, string(hash), store.RoleAdmin); err != nil {
		return "", err
	}
	return username, nil
}

// Login verifies credentials and, on success, creates a session and returns its
// token. Constant-ish behaviour: a missing user still runs through an error.
func (s *Service) Login(username, password string) (token string, err error) {
	u, err := s.store.GetUserByName(username)
	if err != nil {
		return "", err
	}
	if u == nil {
		// Run a dummy compare to reduce username-enumeration timing signal.
		_ = bcrypt.CompareHashAndPassword([]byte("$2a$10$invalidinvalidinvalidinvalidinvalidinvalidinvalidinv"), []byte(password))
		return "", ErrInvalidCredentials
	}
	if err := bcrypt.CompareHashAndPassword([]byte(u.PasswordHash), []byte(password)); err != nil {
		return "", ErrInvalidCredentials
	}
	token, err = newToken()
	if err != nil {
		return "", err
	}
	if err := s.store.CreateSession(token, u.ID, time.Now().Add(sessionTTL)); err != nil {
		return "", err
	}
	return token, nil
}

// Logout deletes the session for the given token.
func (s *Service) Logout(token string) error {
	if token == "" {
		return nil
	}
	return s.store.DeleteSession(token)
}

// ChangePassword updates the password for the given user id after verifying the
// current password.
func (s *Service) ChangePassword(userID uint, current, next string) error {
	u, err := s.userByID(userID)
	if err != nil {
		return err
	}
	if u == nil {
		return ErrInvalidCredentials
	}
	if err := bcrypt.CompareHashAndPassword([]byte(u.PasswordHash), []byte(current)); err != nil {
		return ErrInvalidCredentials
	}
	if len(next) < 8 {
		return errors.New("new password must be at least 8 characters")
	}
	hash, err := bcrypt.GenerateFromPassword([]byte(next), bcrypt.DefaultCost)
	if err != nil {
		return err
	}
	return s.store.UpdatePassword(userID, string(hash))
}

// userByID looks up a user by primary key.
func (s *Service) userByID(id uint) (*store.User, error) {
	var u store.User
	err := s.store.DB().First(&u, id).Error
	if err != nil {
		if strings.Contains(err.Error(), "record not found") {
			return nil, nil
		}
		return nil, err
	}
	return &u, nil
}

// SetCookie writes the session cookie onto the response.
func (s *Service) SetCookie(w http.ResponseWriter, token string) {
	http.SetCookie(w, &http.Cookie{
		Name:     CookieName,
		Value:    token,
		Path:     "/",
		HttpOnly: true,
		Secure:   s.secure,
		SameSite: http.SameSiteLaxMode,
		Expires:  time.Now().Add(sessionTTL),
	})
}

// ClearCookie expires the session cookie.
func (s *Service) ClearCookie(w http.ResponseWriter) {
	http.SetCookie(w, &http.Cookie{
		Name:     CookieName,
		Value:    "",
		Path:     "/",
		HttpOnly: true,
		Secure:   s.secure,
		SameSite: http.SameSiteLaxMode,
		MaxAge:   -1,
	})
}

// CurrentUser resolves the user behind a request's session cookie, or
// (nil, nil) when unauthenticated/expired.
func (s *Service) CurrentUser(r *http.Request) (*store.User, error) {
	c, err := r.Cookie(CookieName)
	if err != nil || c.Value == "" {
		return nil, nil
	}
	sess, err := s.store.GetSession(c.Value)
	if err != nil {
		return nil, err
	}
	if sess == nil {
		return nil, nil
	}
	if time.Now().After(sess.ExpiresAt) {
		_ = s.store.DeleteSession(c.Value)
		return nil, nil
	}
	return s.userByID(sess.UserID)
}

// Middleware rejects unauthenticated requests with 401 and otherwise stores the
// user in the request context (retrieve with UserFromContext).
func (s *Service) Middleware(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		u, err := s.CurrentUser(r)
		if err != nil {
			http.Error(w, "auth error", http.StatusInternalServerError)
			return
		}
		if u == nil {
			http.Error(w, "unauthorized", http.StatusUnauthorized)
			return
		}
		ctx := context.WithValue(r.Context(), userCtxKey, u)
		next.ServeHTTP(w, r.WithContext(ctx))
	})
}

// UserFromContext returns the authenticated user stored by Middleware.
func UserFromContext(ctx context.Context) *store.User {
	u, _ := ctx.Value(userCtxKey).(*store.User)
	return u
}

// newToken returns a cryptographically random opaque session token.
func newToken() (string, error) {
	b := make([]byte, 32)
	if _, err := rand.Read(b); err != nil {
		return "", err
	}
	return hex.EncodeToString(b), nil
}
