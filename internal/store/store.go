package store

import (
	"errors"
	"fmt"
	stdlog "log"
	"os"
	"time"

	"github.com/glebarez/sqlite" // pure-Go SQLite driver: no cgo, simpler container build
	"gorm.io/gorm"
	"gorm.io/gorm/clause"
	"gorm.io/gorm/logger"
)

// Store wraps the GORM DB handle and exposes the repository methods used by the
// rest of the control plane. One Store is shared process-wide.
type Store struct {
	db *gorm.DB
}

// Open opens (creating if needed) the SQLite database at path, runs AutoMigrate
// for all models, and seeds the local host. Pass ":memory:" for tests.
func Open(path string) (*Store, error) {
	gdb, err := gorm.Open(sqlite.Open(path), &gorm.Config{
		// Ignore ErrRecordNotFound in the logger: our repo methods use
		// "first row or default" lookups (settings, users, sessions) where a
		// miss is normal control flow, not an error worth logging.
		Logger: logger.New(stdlog.New(os.Stderr, "", stdlog.LstdFlags), logger.Config{
			LogLevel:                  logger.Warn,
			IgnoreRecordNotFoundError: true,
		}),
	})
	if err != nil {
		return nil, fmt.Errorf("open sqlite %q: %w", path, err)
	}
	if err := gdb.AutoMigrate(AllModels()...); err != nil {
		return nil, fmt.Errorf("automigrate: %w", err)
	}
	s := &Store{db: gdb}
	if err := s.seedLocalHost(); err != nil {
		return nil, fmt.Errorf("seed local host: %w", err)
	}
	return s, nil
}

// seedLocalHost ensures the local Docker host exists as id 1.
func (s *Store) seedLocalHost() error {
	var n int64
	if err := s.db.Model(&Host{}).Where("id = ?", LocalHostID).Count(&n).Error; err != nil {
		return err
	}
	if n > 0 {
		return nil
	}
	h := &Host{
		ID:     LocalHostID,
		Name:   "local",
		Kind:   HostKindLocal,
		Status: HostStatusOnline,
	}
	return s.db.Create(h).Error
}

// DB exposes the underlying handle for advanced/ad-hoc queries (e.g. server
// pagination). Prefer the typed repo methods below where they exist.
func (s *Store) DB() *gorm.DB { return s.db }

// ---- Users ----

// CreateUser inserts a new user with an already-hashed password and a role.
func (s *Store) CreateUser(username, passwordHash, role string) (*User, error) {
	if role == "" {
		role = RoleAdmin
	}
	u := &User{Username: username, PasswordHash: passwordHash, Role: role}
	if err := s.db.Create(u).Error; err != nil {
		return nil, err
	}
	return u, nil
}

// GetUserByName returns the user or (nil, nil) when not found.
func (s *Store) GetUserByName(username string) (*User, error) {
	var u User
	err := s.db.Where("username = ?", username).First(&u).Error
	if errors.Is(err, gorm.ErrRecordNotFound) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	return &u, nil
}

// GetUser returns a user by id or (nil, nil) when not found.
func (s *Store) GetUser(id uint) (*User, error) {
	var u User
	err := s.db.First(&u, id).Error
	if errors.Is(err, gorm.ErrRecordNotFound) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	return &u, nil
}

// ListUsers returns all users ordered by id.
func (s *Store) ListUsers() ([]User, error) {
	var us []User
	err := s.db.Order("id").Find(&us).Error
	return us, err
}

// CountUsers reports how many users exist (used to decide first-run admin seed).
func (s *Store) CountUsers() (int64, error) {
	var n int64
	err := s.db.Model(&User{}).Count(&n).Error
	return n, err
}

// UpdatePassword sets a new bcrypt hash for a user.
func (s *Store) UpdatePassword(userID uint, passwordHash string) error {
	return s.db.Model(&User{}).Where("id = ?", userID).
		Update("password_hash", passwordHash).Error
}

// SetUserRole changes a user's role.
func (s *Store) SetUserRole(userID uint, role string) error {
	return s.db.Model(&User{}).Where("id = ?", userID).Update("role", role).Error
}

// DeleteUser removes a user and its sessions.
func (s *Store) DeleteUser(userID uint) error {
	if err := s.db.Where("user_id = ?", userID).Delete(&Session{}).Error; err != nil {
		return err
	}
	return s.db.Delete(&User{}, userID).Error
}

// ---- Sessions ----

// CreateSession persists a login session.
func (s *Store) CreateSession(token string, userID uint, expiresAt time.Time) error {
	return s.db.Create(&Session{Token: token, UserID: userID, ExpiresAt: expiresAt}).Error
}

// GetSession returns the session or (nil, nil) when not found.
func (s *Store) GetSession(token string) (*Session, error) {
	var sess Session
	err := s.db.Where("token = ?", token).First(&sess).Error
	if errors.Is(err, gorm.ErrRecordNotFound) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	return &sess, nil
}

// DeleteSession removes a single session (logout).
func (s *Store) DeleteSession(token string) error {
	return s.db.Where("token = ?", token).Delete(&Session{}).Error
}

// DeleteExpiredSessions purges sessions past their expiry.
func (s *Store) DeleteExpiredSessions(now time.Time) error {
	return s.db.Where("expires_at < ?", now).Delete(&Session{}).Error
}

// ---- Settings ----

// GetSetting returns the value for key, or (def) when unset.
func (s *Store) GetSetting(key, def string) (string, error) {
	var st Setting
	err := s.db.Where("key = ?", key).First(&st).Error
	if errors.Is(err, gorm.ErrRecordNotFound) {
		return def, nil
	}
	if err != nil {
		return "", err
	}
	return st.Value, nil
}

// SetSetting upserts a key/value pair.
func (s *Store) SetSetting(key, value string) error {
	st := Setting{Key: key, Value: value, UpdatedAt: time.Now()}
	return s.db.Save(&st).Error
}

// ---- Hosts (P2) ----

// CreateHost inserts a new host.
func (s *Store) CreateHost(h *Host) error {
	return s.db.Create(h).Error
}

// GetHost returns a host by id or (nil, nil) when not found.
func (s *Store) GetHost(id uint) (*Host, error) {
	var h Host
	err := s.db.First(&h, id).Error
	if errors.Is(err, gorm.ErrRecordNotFound) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	return &h, nil
}

// GetHostByName returns a host by name or (nil, nil) when not found.
func (s *Store) GetHostByName(name string) (*Host, error) {
	var h Host
	err := s.db.Where("name = ?", name).First(&h).Error
	if errors.Is(err, gorm.ErrRecordNotFound) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	return &h, nil
}

// ListHosts returns all hosts ordered by id.
func (s *Store) ListHosts() ([]Host, error) {
	var hs []Host
	err := s.db.Order("id").Find(&hs).Error
	return hs, err
}

// UpdateHostStatus sets a host's status, version and last-seen time.
func (s *Store) UpdateHostStatus(id uint, status, version, address string, seen time.Time) error {
	return s.db.Model(&Host{}).Where("id = ?", id).Updates(map[string]any{
		"status":        status,
		"agent_version": version,
		"address":       address,
		"last_seen_at":  seen,
		"updated_at":    time.Now(),
	}).Error
}

// UpdateHost mutates user-editable fields of a host. The local host (id 1) only
// allows a Name change (its Address/Token are meaningless — it uses the mounted
// docker.sock). For agent hosts, empty address/token are left unchanged so a
// rename-only request need not re-send the token. Name must be non-empty and
// unique (enforced by the Name unique index).
func (s *Store) UpdateHost(id uint, name, address, token string) error {
	h, err := s.GetHost(id)
	if err != nil {
		return err
	}
	if h == nil {
		return errors.New("host not found")
	}
	updates := map[string]any{"updated_at": time.Now()}
	if name != "" {
		updates["name"] = name
	}
	if h.Kind != HostKindLocal {
		if address != "" {
			updates["address"] = address
		}
		if token != "" {
			updates["token"] = token
		}
	}
	return s.db.Model(&Host{}).Where("id = ?", id).Updates(updates).Error
}

// DeleteHost removes a host and its container-scoped rows. The local host
// (id 1) cannot be deleted.
func (s *Store) DeleteHost(id uint) error {
	if id == LocalHostID {
		return errors.New("cannot delete the local host")
	}
	if err := s.db.Where("host_id = ?", id).Delete(&ContainerPref{}).Error; err != nil {
		return err
	}
	if err := s.db.Where("host_id = ?", id).Delete(&ContainerCache{}).Error; err != nil {
		return err
	}
	return s.db.Delete(&Host{}, id).Error
}

// ---- Container preferences (host-aware) ----

// GetAutoUpdate returns the per-container auto-update toggle (false when unset).
func (s *Store) GetAutoUpdate(hostID uint, name string) (bool, error) {
	var p ContainerPref
	err := s.db.Where("host_id = ? AND name = ?", hostID, name).First(&p).Error
	if errors.Is(err, gorm.ErrRecordNotFound) {
		return false, nil
	}
	if err != nil {
		return false, err
	}
	return p.AutoUpdate, nil
}

// SetAutoUpdate upserts the per-container auto-update toggle.
func (s *Store) SetAutoUpdate(hostID uint, name string, auto bool) error {
	p := ContainerPref{HostID: hostID, Name: name, AutoUpdate: auto, UpdatedAt: time.Now()}
	return s.db.Clauses(clause.OnConflict{
		Columns:   []clause.Column{{Name: "host_id"}, {Name: "name"}},
		DoUpdates: clause.AssignmentColumns([]string{"auto_update", "updated_at"}),
	}).Create(&p).Error
}

// AutoUpdatePrefsForHost returns name->auto for a host's stored prefs.
func (s *Store) AutoUpdatePrefsForHost(hostID uint) (map[string]bool, error) {
	var prefs []ContainerPref
	if err := s.db.Where("host_id = ?", hostID).Find(&prefs).Error; err != nil {
		return nil, err
	}
	out := make(map[string]bool, len(prefs))
	for _, p := range prefs {
		out[p.Name] = p.AutoUpdate
	}
	return out, nil
}

// ---- Container cache (host-aware) ----

// UpsertCache writes the latest known view of a container.
func (s *Store) UpsertCache(c *ContainerCache) error {
	c.UpdatedAt = time.Now()
	return s.db.Save(c).Error
}

// ListCache returns all cached containers for a host ordered by name.
func (s *Store) ListCache(hostID uint) ([]ContainerCache, error) {
	var cs []ContainerCache
	err := s.db.Where("host_id = ?", hostID).Order("name").Find(&cs).Error
	return cs, err
}

// ListAllCache returns cached containers across all hosts.
func (s *Store) ListAllCache() ([]ContainerCache, error) {
	var cs []ContainerCache
	err := s.db.Order("host_id, name").Find(&cs).Error
	return cs, err
}

// DeleteCacheExcept removes cached rows for a host that are not present in the
// latest inventory. Passing an empty names slice clears the host cache.
func (s *Store) DeleteCacheExcept(hostID uint, names []string) error {
	q := s.db.Where("host_id = ?", hostID)
	if len(names) == 0 {
		return q.Delete(&ContainerCache{}).Error
	}
	return q.Where("name NOT IN ?", names).Delete(&ContainerCache{}).Error
}

// GetCache returns one cached container, or (nil, nil) if absent.
func (s *Store) GetCache(hostID uint, name string) (*ContainerCache, error) {
	var c ContainerCache
	err := s.db.Where("host_id = ? AND name = ?", hostID, name).First(&c).Error
	if errors.Is(err, gorm.ErrRecordNotFound) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	return &c, nil
}

// ---- Update events (history, host-aware) ----

// AddEvent appends an update history record.
func (s *Store) AddEvent(e *UpdateEvent) error {
	return s.db.Create(e).Error
}

// ListEvents returns a page of history (newest first) plus the total count.
// hostID 0 means all hosts.
func (s *Store) ListEvents(hostID uint, offset, limit int) ([]UpdateEvent, int64, error) {
	var (
		events []UpdateEvent
		total  int64
	)
	q := s.db.Model(&UpdateEvent{})
	if hostID != 0 {
		q = q.Where("host_id = ?", hostID)
	}
	if err := q.Count(&total).Error; err != nil {
		return nil, 0, err
	}
	qq := s.db.Model(&UpdateEvent{})
	if hostID != 0 {
		qq = qq.Where("host_id = ?", hostID)
	}
	err := qq.Order("created_at DESC").Offset(offset).Limit(limit).Find(&events).Error
	return events, total, err
}

// ---- Detection runs ----

// AddDetectionRun records one detection pass.
func (s *Store) AddDetectionRun(r *DetectionRun) error {
	return s.db.Create(r).Error
}

// LastDetectionRun returns the most recent detection pass, or (nil, nil) if none.
func (s *Store) LastDetectionRun() (*DetectionRun, error) {
	var r DetectionRun
	err := s.db.Order("started_at DESC").First(&r).Error
	if errors.Is(err, gorm.ErrRecordNotFound) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	return &r, nil
}

// ---- Notify templates (P3) ----

// GetTemplate returns the template for an event, or (nil, nil) if unset.
func (s *Store) GetTemplate(event string) (*NotifyTemplate, error) {
	var t NotifyTemplate
	err := s.db.Where("event = ?", event).First(&t).Error
	if errors.Is(err, gorm.ErrRecordNotFound) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	return &t, nil
}

// ListTemplates returns all stored templates.
func (s *Store) ListTemplates() ([]NotifyTemplate, error) {
	var ts []NotifyTemplate
	err := s.db.Order("event").Find(&ts).Error
	return ts, err
}

// SaveTemplate upserts a template for an event.
func (s *Store) SaveTemplate(t *NotifyTemplate) error {
	t.UpdatedAt = time.Now()
	return s.db.Save(t).Error
}

// DeleteTemplate removes a template (reverting that event to the built-in default).
func (s *Store) DeleteTemplate(event string) error {
	return s.db.Where("event = ?", event).Delete(&NotifyTemplate{}).Error
}

// ---- Registry credentials (P4) ----

// SaveCredential upserts a registry credential (Registry is the unique key).
func (s *Store) SaveCredential(c *RegistryCredential) error {
	c.UpdatedAt = time.Now()
	var existing RegistryCredential
	err := s.db.Where("registry = ?", c.Registry).First(&existing).Error
	if err == nil {
		c.ID = existing.ID
		c.CreatedAt = existing.CreatedAt
		return s.db.Save(c).Error
	}
	if errors.Is(err, gorm.ErrRecordNotFound) {
		c.CreatedAt = time.Now()
		return s.db.Create(c).Error
	}
	return err
}

// ListCredentials returns all stored registry credentials.
func (s *Store) ListCredentials() ([]RegistryCredential, error) {
	var cs []RegistryCredential
	err := s.db.Order("registry").Find(&cs).Error
	return cs, err
}

// DeleteCredential removes a registry credential by id.
func (s *Store) DeleteCredential(id uint) error {
	return s.db.Delete(&RegistryCredential{}, id).Error
}

// ---- Pending approvals (P4) ----

// CreateApproval inserts a pending approval. If a pending row already exists for
// the same (host, container, toDigest), it is returned instead of duplicated.
func (s *Store) CreateApproval(a *PendingApproval) (*PendingApproval, error) {
	var existing PendingApproval
	err := s.db.Where("host_id = ? AND container_name = ? AND to_digest = ? AND status = ?",
		a.HostID, a.ContainerName, a.ToDigest, ApprovalPending).First(&existing).Error
	if err == nil {
		return &existing, nil
	}
	if !errors.Is(err, gorm.ErrRecordNotFound) {
		return nil, err
	}
	a.Status = ApprovalPending
	a.CreatedAt = time.Now()
	if err := s.db.Create(a).Error; err != nil {
		return nil, err
	}
	return a, nil
}

// GetApproval returns a pending approval by id or (nil, nil).
func (s *Store) GetApproval(id uint) (*PendingApproval, error) {
	var a PendingApproval
	err := s.db.First(&a, id).Error
	if errors.Is(err, gorm.ErrRecordNotFound) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	return &a, nil
}

// ListPendingApprovals returns all pending approvals (optionally for one host).
func (s *Store) ListPendingApprovals(hostID uint) ([]PendingApproval, error) {
	var as []PendingApproval
	q := s.db.Where("status = ?", ApprovalPending)
	if hostID != 0 {
		q = q.Where("host_id = ?", hostID)
	}
	err := q.Order("created_at DESC").Find(&as).Error
	return as, err
}

// DecideApproval sets an approval's decision.
func (s *Store) DecideApproval(id uint, status string, userID uint) error {
	return s.db.Model(&PendingApproval{}).Where("id = ?", id).Updates(map[string]any{
		"status":     status,
		"decided_at": time.Now(),
		"decided_by": userID,
	}).Error
}

// ---- Audit events ----

// AddAuditEvent appends a successful management operation audit record.
func (s *Store) AddAuditEvent(e *AuditEvent) error {
	if e.CreatedAt.IsZero() {
		e.CreatedAt = time.Now()
	}
	return s.db.Create(e).Error
}

// ListAuditEvents returns a page of audit events, newest first.
func (s *Store) ListAuditEvents(offset, limit int) ([]AuditEvent, int64, error) {
	var (
		events []AuditEvent
		total  int64
	)
	if err := s.db.Model(&AuditEvent{}).Count(&total).Error; err != nil {
		return nil, 0, err
	}
	err := s.db.Model(&AuditEvent{}).
		Order("created_at DESC, id DESC").
		Offset(offset).
		Limit(limit).
		Find(&events).Error
	return events, total, err
}
