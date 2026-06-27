// RBAC middleware (P4). requireRole gates a route on the authenticated user's
// role. Roles are ordered admin > operator > viewer; a route requiring
// operator also admits admin. Auth (session) must run first so the user is in
// context.
package server

import (
	"net/http"

	"github.com/xxllllll/dockerdog/internal/auth"
	"github.com/xxllllll/dockerdog/internal/store"
)

// roleRank orders roles for "at least" comparisons.
func roleRank(role string) int {
	switch role {
	case store.RoleAdmin:
		return 3
	case store.RoleOperator:
		return 2
	case store.RoleViewer:
		return 1
	default:
		return 0
	}
}

// requireRole returns middleware that admits only users whose role is at least
// the given minimum. It must be mounted inside the session-authenticated group.
func (s *Server) requireRole(min string) func(http.Handler) http.Handler {
	want := roleRank(min)
	return func(next http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			u := auth.UserFromContext(r.Context())
			if u == nil {
				writeErr(w, http.StatusUnauthorized, "unauthorized")
				return
			}
			if roleRank(u.Role) < want {
				writeErr(w, http.StatusForbidden, "insufficient role: requires "+min)
				return
			}
			next.ServeHTTP(w, r)
		})
	}
}
