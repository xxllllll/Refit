package auth

import (
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/xxllllll/dockerdog/internal/store"
)

func newTestService(t *testing.T) *Service {
	t.Helper()
	st, err := store.Open(":memory:")
	if err != nil {
		t.Fatalf("open store: %v", err)
	}
	return NewService(st, false)
}

func TestEnsureAdminAndLogin(t *testing.T) {
	s := newTestService(t)

	// First run seeds the admin.
	name, err := s.EnsureAdmin("admin", "supersecret")
	if err != nil {
		t.Fatalf("EnsureAdmin: %v", err)
	}
	if name != "admin" {
		t.Fatalf("expected admin created, got %q", name)
	}

	// Second run is a no-op (does not clobber).
	name, err = s.EnsureAdmin("admin", "different")
	if err != nil {
		t.Fatalf("EnsureAdmin 2nd: %v", err)
	}
	if name != "" {
		t.Fatalf("expected no-op on existing user, got %q", name)
	}

	// Wrong password fails.
	if _, err := s.Login("admin", "wrong"); err != ErrInvalidCredentials {
		t.Fatalf("expected ErrInvalidCredentials, got %v", err)
	}

	// Unknown user fails.
	if _, err := s.Login("nobody", "supersecret"); err != ErrInvalidCredentials {
		t.Fatalf("expected ErrInvalidCredentials for unknown user, got %v", err)
	}

	// Correct password succeeds and yields a token.
	token, err := s.Login("admin", "supersecret")
	if err != nil {
		t.Fatalf("Login: %v", err)
	}
	if token == "" {
		t.Fatal("expected non-empty token")
	}

	// Token resolves to the user.
	req := httptest.NewRequest(http.MethodGet, "/", nil)
	req.AddCookie(&http.Cookie{Name: CookieName, Value: token})
	u, err := s.CurrentUser(req)
	if err != nil || u == nil {
		t.Fatalf("CurrentUser: u=%v err=%v", u, err)
	}
	if u.Username != "admin" {
		t.Fatalf("expected admin, got %q", u.Username)
	}

	// Logout invalidates the session.
	if err := s.Logout(token); err != nil {
		t.Fatalf("Logout: %v", err)
	}
	u, err = s.CurrentUser(req)
	if err != nil {
		t.Fatalf("CurrentUser after logout: %v", err)
	}
	if u != nil {
		t.Fatal("expected nil user after logout")
	}
}

func TestEnsureAdminNoPassword(t *testing.T) {
	s := newTestService(t)
	if _, err := s.EnsureAdmin("admin", ""); err == nil {
		t.Fatal("expected error when no users and no password")
	}
}

func TestMiddlewareGuards(t *testing.T) {
	s := newTestService(t)
	if _, err := s.EnsureAdmin("admin", "supersecret"); err != nil {
		t.Fatalf("EnsureAdmin: %v", err)
	}
	token, _ := s.Login("admin", "supersecret")

	guarded := s.Middleware(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if u := UserFromContext(r.Context()); u == nil {
			t.Error("expected user in context")
		}
		w.WriteHeader(http.StatusOK)
	}))

	// No cookie → 401.
	rec := httptest.NewRecorder()
	guarded.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/api/x", nil))
	if rec.Code != http.StatusUnauthorized {
		t.Fatalf("expected 401, got %d", rec.Code)
	}

	// Valid cookie → 200.
	rec = httptest.NewRecorder()
	req := httptest.NewRequest(http.MethodGet, "/api/x", nil)
	req.AddCookie(&http.Cookie{Name: CookieName, Value: token})
	guarded.ServeHTTP(rec, req)
	if rec.Code != http.StatusOK {
		t.Fatalf("expected 200, got %d", rec.Code)
	}
}

func TestChangePassword(t *testing.T) {
	s := newTestService(t)
	if _, err := s.EnsureAdmin("admin", "supersecret"); err != nil {
		t.Fatalf("EnsureAdmin: %v", err)
	}
	u, _ := s.store.GetUserByName("admin")

	// Wrong current password rejected.
	if err := s.ChangePassword(u.ID, "wrong", "newpassword"); err != ErrInvalidCredentials {
		t.Fatalf("expected ErrInvalidCredentials, got %v", err)
	}
	// Too-short new password rejected.
	if err := s.ChangePassword(u.ID, "supersecret", "short"); err == nil {
		t.Fatal("expected error for short password")
	}
	// Valid change works and new password logs in.
	if err := s.ChangePassword(u.ID, "supersecret", "newpassword"); err != nil {
		t.Fatalf("ChangePassword: %v", err)
	}
	if _, err := s.Login("admin", "newpassword"); err != nil {
		t.Fatalf("login with new password: %v", err)
	}
}
