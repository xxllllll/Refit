package server

import (
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"strconv"
	"strings"
	"time"

	"github.com/go-chi/chi/v5"
	"github.com/xxllllll/dockerdog/internal/auth"
	"github.com/xxllllll/dockerdog/internal/engine"
	"github.com/xxllllll/dockerdog/internal/notify"
	"github.com/xxllllll/dockerdog/internal/store"
)

// writeJSON marshals v as JSON with the given status code.
func writeJSON(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	if v != nil {
		_ = json.NewEncoder(w).Encode(v)
	}
}

// writeErr writes a JSON {"error": msg} body with the given status.
func writeErr(w http.ResponseWriter, status int, msg string) {
	writeJSON(w, status, map[string]string{"error": msg})
}

// hostIDParam parses the host id from the request, defaulting to the local
// host (1). Container routes carry hostId as a query parameter, while a few
// older call sites may still pass a chi URL param; prefer the query value so
// /api/containers?hostId=2 actually scopes to the selected remote host.
func hostIDParam(r *http.Request) uint {
	v := r.URL.Query().Get("hostId")
	if v == "" {
		v = chi.URLParam(r, "hostId")
	}
	if v == "" {
		return store.LocalHostID
	}
	n, err := strconv.ParseUint(v, 10, 64)
	if err != nil || n == 0 {
		return store.LocalHostID
	}
	return uint(n)
}

func decodeJSON(r *http.Request, v any) error {
	return json.NewDecoder(r.Body).Decode(v)
}

// ---- Auth handlers ----

type loginReq struct {
	Username string `json:"username"`
	Password string `json:"password"`
}

func (s *Server) handleLogin(w http.ResponseWriter, r *http.Request) {
	var req loginReq
	if err := decodeJSON(r, &req); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid request body")
		return
	}
	token, err := s.auth.Login(req.Username, req.Password)
	if err != nil {
		if errors.Is(err, auth.ErrInvalidCredentials) {
			writeErr(w, http.StatusUnauthorized, "invalid username or password")
			return
		}
		writeErr(w, http.StatusInternalServerError, "login failed")
		return
	}
	s.auth.SetCookie(w, token)
	u, _ := s.store.GetUserByName(req.Username)
	role := store.RoleAdmin
	if u != nil {
		role = u.Role
	}
	writeJSON(w, http.StatusOK, map[string]string{"username": req.Username, "role": role})
}

func (s *Server) handleLogout(w http.ResponseWriter, r *http.Request) {
	if c, err := r.Cookie(auth.CookieName); err == nil {
		_ = s.auth.Logout(c.Value)
	}
	s.auth.ClearCookie(w)
	writeJSON(w, http.StatusOK, map[string]string{"status": "ok"})
}

func (s *Server) handleMe(w http.ResponseWriter, r *http.Request) {
	u := auth.UserFromContext(r.Context())
	if u == nil {
		writeErr(w, http.StatusUnauthorized, "unauthorized")
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"id": u.ID, "username": u.Username, "role": u.Role})
}

// ---- Container handlers (host-aware) ----

func (s *Server) handleListContainers(w http.ResponseWriter, r *http.Request) {
	// hostId=0 (explicit) → aggregate across all connected hosts. Absent or a
	// specific id → that single host (absent defaults to local).
	scopeID := hostIDParam(r)
	if v := r.URL.Query().Get("hostId"); v == "0" {
		scopeID = 0
		list, err := s.orch.ListAllContainers(r.Context())
		if err != nil {
			writeErr(w, http.StatusInternalServerError, "failed to list containers: "+err.Error())
			return
		}
		writeJSON(w, http.StatusOK, s.containersResponse(scopeID, list))
		return
	}
	list, err := s.orch.ListContainers(r.Context(), scopeID)
	if err != nil {
		writeErr(w, http.StatusInternalServerError, "failed to list containers: "+err.Error())
		return
	}
	writeJSON(w, http.StatusOK, s.containersResponse(scopeID, list))
}

func (s *Server) containersResponse(hostID uint, list []ContainerDTO) ContainersResponse {
	snapshotAt, stale, refreshing, hostErrors := s.orch.SnapshotState(hostID)
	if stale && !refreshing && s.orch.RefreshContainersAsync(hostID) {
		refreshing = true
	}
	resp := ContainersResponse{
		Containers: list,
		HostID:     hostID,
		SnapshotAt: snapshotAt,
		Refreshing: refreshing,
		Stale:      stale,
		HostErrors: hostErrors,
	}
	if s.store != nil {
		last, _ := s.store.LastDetectionRun()
		if last != nil {
			resp.LastDetection = &DetectionRunDTO{
				ID:         last.ID,
				StartedAt:  last.StartedAt,
				FinishedAt: last.FinishedAt,
				Checked:    last.Checked,
				Found:      last.Found,
			}
		}
	}
	return resp
}

func (s *Server) handleRefreshContainers(w http.ResponseWriter, r *http.Request) {
	hostID := hostIDParam(r)
	if r.URL.Query().Get("hostId") == "0" {
		hostID = 0
	}
	started := s.orch.RefreshContainersAsync(hostID)
	writeJSON(w, http.StatusAccepted, map[string]any{
		"hostId":     hostID,
		"refreshing": true,
		"started":    started,
	})
}

func (s *Server) handleUpdateContainer(w http.ResponseWriter, r *http.Request) {
	hostID := hostIDParam(r)
	name := chi.URLParam(r, "name")
	actor := auth.UserFromContext(r.Context())
	var actorID uint
	if actor != nil {
		actorID = actor.ID
	}
	res, err := s.orch.UpdateOne(r.Context(), hostID, name, actorID)
	if err != nil {
		if errors.Is(err, ErrBusy) {
			writeErr(w, http.StatusConflict, "a detect/update pass is already running")
			return
		}
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, res)
}

func (s *Server) handleUpdateAll(w http.ResponseWriter, r *http.Request) {
	actor := auth.UserFromContext(r.Context())
	var actorID uint
	if actor != nil {
		actorID = actor.ID
	}
	// hostId=0 (explicit) → update across all connected hosts; otherwise scope
	// to the single host (absent defaults to local).
	var (
		res []engine.UpdateResult
		err error
	)
	if v := r.URL.Query().Get("hostId"); v == "0" {
		res, err = s.orch.UpdateAllHosts(r.Context(), actorID)
	} else {
		res, err = s.orch.UpdateAllHost(r.Context(), hostIDParam(r), actorID)
	}
	if err != nil {
		if errors.Is(err, ErrBusy) {
			writeErr(w, http.StatusConflict, "a detect/update pass is already running")
			return
		}
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"results": res})
}

type updateNamesReq struct {
	Names []string `json:"names"`
}

// handleUpdateStack updates a specific set of containers on one host (the
// "update stack" action for a Compose project). The host is taken from the
// usual hostId query param; the container names come from the body. Runs under
// the orchestrator's single-flight lock so it can't interleave with a scheduled
// pass.
func (s *Server) handleUpdateStack(w http.ResponseWriter, r *http.Request) {
	var req updateNamesReq
	if err := decodeJSON(r, &req); err != nil || len(req.Names) == 0 {
		writeErr(w, http.StatusBadRequest, "container names required")
		return
	}
	actor := auth.UserFromContext(r.Context())
	var actorID uint
	if actor != nil {
		actorID = actor.ID
	}
	res, err := s.orch.UpdateNamesHost(r.Context(), hostIDParam(r), req.Names, actorID)
	if err != nil {
		if errors.Is(err, ErrBusy) {
			writeErr(w, http.StatusConflict, "a detect/update pass is already running")
			return
		}
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"results": res})
}

func (s *Server) handleUpdatePlan(w http.ResponseWriter, r *http.Request) {
	var req updateNamesReq
	if err := decodeJSON(r, &req); err != nil && !errors.Is(err, io.EOF) {
		writeErr(w, http.StatusBadRequest, "invalid request body")
		return
	}
	hostID := hostIDParam(r)
	if r.URL.Query().Get("hostId") == "0" {
		hostID = 0
	}
	plan, err := s.orch.PlanUpdates(r.Context(), hostID, req.Names)
	if err != nil {
		if errors.Is(err, ErrBusy) {
			writeErr(w, http.StatusConflict, "a detect/update pass is already running")
			return
		}
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, plan)
}

type autoUpdateReq struct {
	AutoUpdate bool `json:"autoUpdate"`
}

func (s *Server) handleSetAutoUpdate(w http.ResponseWriter, r *http.Request) {
	hostID := hostIDParam(r)
	name := chi.URLParam(r, "name")
	var req autoUpdateReq
	if err := decodeJSON(r, &req); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid request body")
		return
	}
	if err := s.store.SetAutoUpdate(hostID, name, req.AutoUpdate); err != nil {
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"name": name, "autoUpdate": req.AutoUpdate})
}

func (s *Server) handleDetect(w http.ResponseWriter, r *http.Request) {
	// Detect Now follows the current containers-page host scope and also applies
	// eligible auto-updates immediately. With auto-update off it remains a pure
	// scan; with auto-update on and policy gates open, a stale container is
	// updated in the same pass.
	var (
		summary DetectSummary
		err     error
	)
	if v := r.URL.Query().Get("hostId"); v != "" && v != "0" {
		summary, err = s.orch.DetectHost(r.Context(), hostIDParam(r), true)
	} else {
		summary, err = s.orch.DetectAll(r.Context(), true)
	}
	if err != nil {
		if errors.Is(err, ErrBusy) {
			writeErr(w, http.StatusConflict, "a detect/update pass is already running")
			return
		}
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, summary)
}

// ---- History ----

func (s *Server) handleHistory(w http.ResponseWriter, r *http.Request) {
	page := 1
	if p := r.URL.Query().Get("page"); p != "" {
		if n, err := strconv.Atoi(p); err == nil && n > 0 {
			page = n
		}
	}
	// hostId=0 (or absent) → all hosts.
	var hostID uint
	if hv := r.URL.Query().Get("hostId"); hv != "" {
		if n, err := strconv.ParseUint(hv, 10, 64); err == nil {
			hostID = uint(n)
		}
	}
	const pageSize = 50
	events, total, err := s.store.ListEvents(hostID, (page-1)*pageSize, pageSize)
	if err != nil {
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"events":   events,
		"total":    total,
		"page":     page,
		"pageSize": pageSize,
	})
}

func (s *Server) handleAudit(w http.ResponseWriter, r *http.Request) {
	page := 1
	if p := r.URL.Query().Get("page"); p != "" {
		if n, err := strconv.Atoi(p); err == nil && n > 0 {
			page = n
		}
	}
	const pageSize = 50
	events, total, err := s.store.ListAuditEvents((page-1)*pageSize, pageSize)
	if err != nil {
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"events":   events,
		"total":    total,
		"page":     page,
		"pageSize": pageSize,
	})
}

// ---- Settings ----

type settingsDTO struct {
	ScheduleSpec     string   `json:"scheduleSpec"`
	PollInterval     int      `json:"pollInterval"`
	NotificationURLs []string `json:"notificationUrls"`
	NotifyEmoji      bool     `json:"notifyEmoji"`
	NotifyLang       string   `json:"notifyLang"` // "en" | "zh"

	// P4 policy settings.
	ApprovalRequired   bool                   `json:"approvalRequired"`
	HealthCheck        bool                   `json:"healthCheck"`
	HealthTimeout      int                    `json:"healthTimeout"`
	MaintenanceWindows []MaintenanceWindowDTO `json:"maintenanceWindows"`
}

func (s *Server) handleGetSettings(w http.ResponseWriter, r *http.Request) {
	dto, err := s.loadSettings()
	if err != nil {
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, dto)
}

func (s *Server) handlePutSettings(w http.ResponseWriter, r *http.Request) {
	var dto settingsDTO
	if err := decodeJSON(r, &dto); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid request body")
		return
	}
	urlsJSON, _ := json.Marshal(cleanStrings(dto.NotificationURLs))
	winJSON, _ := json.Marshal(dto.MaintenanceWindows)
	_ = s.store.SetSetting(store.SettingScheduleSpec, dto.ScheduleSpec)
	_ = s.store.SetSetting(store.SettingPollInterval, strconv.Itoa(dto.PollInterval))
	_ = s.store.SetSetting(store.SettingNotificationURLs, string(urlsJSON))
	_ = s.store.SetSetting(store.SettingNotifyEmoji, boolStr(dto.NotifyEmoji))
	lang := "en"
	if dto.NotifyLang == "zh" {
		lang = "zh"
	}
	_ = s.store.SetSetting(store.SettingNotifyLang, lang)
	_ = s.store.SetSetting(store.SettingApprovalRequired, boolStr(dto.ApprovalRequired))
	_ = s.store.SetSetting(store.SettingHealthCheck, boolStr(dto.HealthCheck))
	if dto.HealthTimeout <= 0 {
		dto.HealthTimeout = 30
	}
	_ = s.store.SetSetting(store.SettingHealthTimeout, strconv.Itoa(dto.HealthTimeout))
	_ = s.store.SetSetting(store.SettingMaintenanceWindows, string(winJSON))

	s.applySettings()
	s.audit(r, "settings.update", "settings", "global", "Updated settings", map[string]any{
		"pollInterval":       dto.PollInterval,
		"scheduleSet":        strings.TrimSpace(dto.ScheduleSpec) != "",
		"notificationUrlCnt": len(cleanStrings(dto.NotificationURLs)),
		"notifyLang":         lang,
		"approvalRequired":   dto.ApprovalRequired,
		"healthCheck":        dto.HealthCheck,
		"healthTimeout":      dto.HealthTimeout,
		"windowCount":        len(dto.MaintenanceWindows),
	})
	writeJSON(w, http.StatusOK, map[string]string{"status": "ok"})
}

func (s *Server) handleTestNotification(w http.ResponseWriter, r *http.Request) {
	var dto settingsDTO
	_ = decodeJSON(r, &dto)
	urls := cleanStrings(dto.NotificationURLs)
	n := s.currentNotifier()
	if len(urls) > 0 {
		n = s.buildNotifier(urls)
	}
	if err := n.Test(); err != nil {
		writeErr(w, http.StatusBadRequest, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, map[string]string{"status": "sent"})
}

// ---- Account ----

type passwordReq struct {
	Current string `json:"current"`
	New     string `json:"new"`
}

func (s *Server) handleChangePassword(w http.ResponseWriter, r *http.Request) {
	u := auth.UserFromContext(r.Context())
	if u == nil {
		writeErr(w, http.StatusUnauthorized, "unauthorized")
		return
	}
	var req passwordReq
	if err := decodeJSON(r, &req); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid request body")
		return
	}
	if err := s.auth.ChangePassword(u.ID, req.Current, req.New); err != nil {
		if errors.Is(err, auth.ErrInvalidCredentials) {
			writeErr(w, http.StatusBadRequest, "current password is incorrect")
			return
		}
		writeErr(w, http.StatusBadRequest, err.Error())
		return
	}
	s.audit(r, "account.password_change", "user", strconv.FormatUint(uint64(u.ID), 10),
		"Changed own password", map[string]any{"username": u.Username})
	writeJSON(w, http.StatusOK, map[string]string{"status": "ok"})
}

// ---- Hosts (P2) ----

func (s *Server) handleListHosts(w http.ResponseWriter, r *http.Request) {
	hosts, err := s.store.ListHosts()
	if err != nil {
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	out := make([]map[string]any, 0, len(hosts))
	for _, h := range hosts {
		compat := s.agentCompatibilityFor(r.Context(), h)
		version := h.AgentVersion
		if compat.AgentVersion != "" {
			version = compat.AgentVersion
		}
		out = append(out, map[string]any{
			"id":              h.ID,
			"name":            h.Name,
			"kind":            h.Kind,
			"status":          h.Status,
			"address":         h.Address,
			"agentVersion":    version,
			"lastSeenAt":      h.LastSeenAt,
			"connected":       compat.Connected,
			"compatibility":   compat.State,
			"controlProtocol": compat.ControlProtocol,
			"workerProtocol":  compat.WorkerProtocol,
			"capabilities":    compat.Capabilities,
			"selfUpdate":      compat.SelfUpdate,
			"probeError":      compat.Message,
		})
	}
	writeJSON(w, http.StatusOK, map[string]any{"hosts": out})
}

type createHostReq struct {
	Name    string `json:"name"`
	Address string `json:"address"` // agent base URL, e.g. http://10.0.0.5:8090
	Token   string `json:"token"`   // shared bearer token the agent expects
}

// handleCreateHost registers a remote agent host (push model: the control plane
// calls the agent at Address using the shared Token). It probes the agent once,
// stores the host, and registers a live remoteWorker.
func (s *Server) handleCreateHost(w http.ResponseWriter, r *http.Request) {
	var req createHostReq
	if err := decodeJSON(r, &req); err != nil || strings.TrimSpace(req.Name) == "" || strings.TrimSpace(req.Address) == "" {
		writeErr(w, http.StatusBadRequest, "host name and address required")
		return
	}
	addr := strings.TrimRight(strings.TrimSpace(req.Address), "/")
	rw := engine.NewRemoteWorker(addr, req.Token)

	// Probe the stable control API so version skew is diagnosed before ordinary
	// worker APIs are used.
	hello, err := rw.ControlHello(r.Context())
	if err != nil {
		writeErr(w, http.StatusBadGateway, "cannot reach agent: "+err.Error())
		return
	}

	h := &store.Host{
		Name:         strings.TrimSpace(req.Name),
		Kind:         store.HostKindAgent,
		Address:      addr,
		Token:        req.Token,
		AgentVersion: hello.AgentVersion,
		Status:       store.HostStatusOnline,
		LastSeenAt:   time.Now(),
	}
	if err := s.store.CreateHost(h); err != nil {
		writeErr(w, http.StatusBadRequest, err.Error())
		return
	}
	if hello.WorkerProtocol == engine.AgentWorkerProtocol {
		s.reg.Set(h.ID, rw)
	}
	s.applyCredentials()
	s.hub.emit(EvtContainersDirty, nil)
	s.audit(r, "host.create", "host", strconv.FormatUint(uint64(h.ID), 10),
		"Created host "+h.Name, map[string]any{
			"name": h.Name, "kind": h.Kind, "address": h.Address, "agentVersion": hello.AgentVersion,
		})
	writeJSON(w, http.StatusCreated, map[string]any{
		"id": h.ID, "name": h.Name, "address": h.Address, "agentVersion": hello.AgentVersion,
	})
}

type updateHostReq struct {
	Name    string `json:"name"`
	Address string `json:"address"`
	Token   string `json:"token"`
}

// handleUpdateHost edits a host. The local host (id 1) is rename-only; agent
// hosts may also change address/token (a blank field is left unchanged so a
// rename need not re-send the token). When an agent's address or token changes,
// the live worker is re-probed and re-registered so the new endpoint takes
// effect immediately.
func (s *Server) handleUpdateHost(w http.ResponseWriter, r *http.Request) {
	id, err := strconv.ParseUint(chi.URLParam(r, "id"), 10, 64)
	if err != nil {
		writeErr(w, http.StatusBadRequest, "invalid host id")
		return
	}
	var req updateHostReq
	if err := decodeJSON(r, &req); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid body")
		return
	}
	req.Name = strings.TrimSpace(req.Name)
	req.Address = strings.TrimRight(strings.TrimSpace(req.Address), "/")
	if req.Name == "" {
		writeErr(w, http.StatusBadRequest, "host name required")
		return
	}

	h, err := s.store.GetHost(uint(id))
	if err != nil {
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	if h == nil {
		writeErr(w, http.StatusNotFound, "host not found")
		return
	}

	// For agent hosts, if the endpoint or token changed, probe the new target
	// before persisting so we fail fast on a bad address/token.
	if h.Kind == store.HostKindAgent {
		newAddr := req.Address
		if newAddr == "" {
			newAddr = h.Address
		}
		newToken := req.Token
		if newToken == "" {
			newToken = h.Token
		}
		if newAddr != h.Address || newToken != h.Token {
			rw := engine.NewRemoteWorker(newAddr, newToken)
			hello, perr := rw.ControlHello(r.Context())
			if perr != nil {
				writeErr(w, http.StatusBadGateway, "cannot reach agent: "+perr.Error())
				return
			}
			if err := s.store.UpdateHost(uint(id), req.Name, newAddr, newToken); err != nil {
				writeErr(w, http.StatusBadRequest, err.Error())
				return
			}
			_ = s.store.UpdateHostStatus(uint(id), store.HostStatusOnline, hello.AgentVersion, newAddr, time.Now())
			if hello.WorkerProtocol == engine.AgentWorkerProtocol {
				s.reg.Set(uint(id), rw)
			} else {
				s.reg.Remove(uint(id))
			}
			s.applyCredentials()
			s.hub.emit(EvtContainersDirty, nil)
			s.audit(r, "host.update", "host", strconv.FormatUint(id, 10),
				"Updated host "+req.Name, map[string]any{"name": req.Name, "address": newAddr})
			writeJSON(w, http.StatusOK, map[string]any{"id": id, "name": req.Name, "address": newAddr})
			return
		}
	}

	// Rename-only (local host, or agent with unchanged endpoint).
	if err := s.store.UpdateHost(uint(id), req.Name, "", ""); err != nil {
		writeErr(w, http.StatusBadRequest, err.Error())
		return
	}
	s.hub.emit(EvtContainersDirty, nil)
	s.audit(r, "host.update", "host", strconv.FormatUint(id, 10),
		"Updated host "+req.Name, map[string]any{"name": req.Name})
	writeJSON(w, http.StatusOK, map[string]any{"id": id, "name": req.Name})
}

func (s *Server) handleAgentSelfUpdate(w http.ResponseWriter, r *http.Request) {
	id, err := strconv.ParseUint(chi.URLParam(r, "id"), 10, 64)
	if err != nil || uint(id) == store.LocalHostID {
		writeErr(w, http.StatusBadRequest, "invalid agent host id")
		return
	}
	h, err := s.store.GetHost(uint(id))
	if err != nil {
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	if h == nil || h.Kind != store.HostKindAgent {
		writeErr(w, http.StatusNotFound, "agent host not found")
		return
	}
	var req engine.AgentSelfUpdateRequest
	if err := decodeJSON(r, &req); err != nil && err != io.EOF {
		writeErr(w, http.StatusBadRequest, "invalid body")
		return
	}
	res, err := engine.NewRemoteWorker(h.Address, h.Token).SelfUpdate(r.Context(), req)
	if err != nil {
		writeErr(w, http.StatusBadGateway, "cannot update agent: "+err.Error())
		return
	}
	s.reg.Remove(uint(id))
	s.hub.emit(EvtHostsDirty, nil)
	writeJSON(w, http.StatusAccepted, res)
}

func (s *Server) handleDeleteHost(w http.ResponseWriter, r *http.Request) {
	id, err := strconv.ParseUint(chi.URLParam(r, "id"), 10, 64)
	if err != nil {
		writeErr(w, http.StatusBadRequest, "invalid host id")
		return
	}
	if uint(id) == store.LocalHostID {
		writeErr(w, http.StatusBadRequest, "cannot delete the local host")
		return
	}
	h, _ := s.store.GetHost(uint(id))
	s.reg.Remove(uint(id))
	if err := s.store.DeleteHost(uint(id)); err != nil {
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	name := strconv.FormatUint(id, 10)
	if h != nil {
		name = h.Name
	}
	s.audit(r, "host.delete", "host", strconv.FormatUint(id, 10),
		"Deleted host "+name, map[string]any{"name": name})
	writeJSON(w, http.StatusOK, map[string]string{"status": "ok"})
}

// ---- Approvals (P4) ----

func (s *Server) handleListApprovals(w http.ResponseWriter, r *http.Request) {
	var hostID uint
	if hv := r.URL.Query().Get("hostId"); hv != "" {
		if n, err := strconv.ParseUint(hv, 10, 64); err == nil {
			hostID = uint(n)
		}
	}
	approvals, err := s.store.ListPendingApprovals(hostID)
	if err != nil {
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"approvals": approvals})
}

func (s *Server) handleApprove(w http.ResponseWriter, r *http.Request) {
	id, err := strconv.ParseUint(chi.URLParam(r, "id"), 10, 64)
	if err != nil {
		writeErr(w, http.StatusBadRequest, "invalid approval id")
		return
	}
	actor := auth.UserFromContext(r.Context())
	var actorID uint
	if actor != nil {
		actorID = actor.ID
	}
	approval, _ := s.store.GetApproval(uint(id))
	res, err := s.orch.ApproveAndUpdate(r.Context(), uint(id), actorID)
	if err != nil {
		if errors.Is(err, ErrBusy) {
			writeErr(w, http.StatusConflict, "a detect/update pass is already running")
			return
		}
		writeErr(w, http.StatusBadRequest, err.Error())
		return
	}
	if approval != nil {
		s.audit(r, "approval.approve", "approval", strconv.FormatUint(id, 10),
			"Approved update for "+approval.ContainerName, map[string]any{
				"hostId": approval.HostID, "container": approval.ContainerName,
			})
	}
	writeJSON(w, http.StatusOK, res)
}

func (s *Server) handleReject(w http.ResponseWriter, r *http.Request) {
	id, err := strconv.ParseUint(chi.URLParam(r, "id"), 10, 64)
	if err != nil {
		writeErr(w, http.StatusBadRequest, "invalid approval id")
		return
	}
	actor := auth.UserFromContext(r.Context())
	var actorID uint
	if actor != nil {
		actorID = actor.ID
	}
	approval, _ := s.store.GetApproval(uint(id))
	if err := s.store.DecideApproval(uint(id), store.ApprovalRejected, actorID); err != nil {
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	// Reset the cached status so it shows as available again.
	if a, _ := s.store.GetApproval(uint(id)); a != nil {
		if c, _ := s.store.GetCache(a.HostID, a.ContainerName); c != nil {
			c.Status = "update_available"
			_ = s.store.UpsertCache(c)
		}
	}
	s.hub.emit(EvtContainersDirty, nil)
	if approval != nil {
		s.audit(r, "approval.reject", "approval", strconv.FormatUint(id, 10),
			"Rejected update for "+approval.ContainerName, map[string]any{
				"hostId": approval.HostID, "container": approval.ContainerName,
			})
	}
	writeJSON(w, http.StatusOK, map[string]string{"status": "ok"})
}

// ---- Notify templates (P3) ----

func (s *Server) handleListTemplates(w http.ResponseWriter, r *http.Request) {
	rows, err := s.store.ListTemplates()
	if err != nil {
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	// Map event -> stored row for quick lookup.
	byEvent := make(map[string]store.NotifyTemplate, len(rows))
	for _, t := range rows {
		byEvent[t.Event] = t
	}
	lang, _ := s.store.GetSetting(store.SettingNotifyLang, "en")
	out := make([]map[string]any, 0, len(notify.AllEvents()))
	for _, ev := range notify.AllEvents() {
		entry := map[string]any{
			"event":       ev,
			"default":     notify.DefaultTemplate(ev, lang),
			"body":        "",
			"enabled":     false,
			"hasOverride": false,
		}
		if t, ok := byEvent[ev]; ok {
			entry["body"] = t.Body
			entry["enabled"] = t.Enabled
			entry["hasOverride"] = true
		}
		out = append(out, entry)
	}
	writeJSON(w, http.StatusOK, map[string]any{"templates": out})
}

type templateReq struct {
	Event   string `json:"event"`
	Body    string `json:"body"`
	Enabled bool   `json:"enabled"`
}

func (s *Server) handleSaveTemplate(w http.ResponseWriter, r *http.Request) {
	var req templateReq
	if err := decodeJSON(r, &req); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid request body")
		return
	}
	if !notify.IsValidEvent(req.Event) {
		writeErr(w, http.StatusBadRequest, "unknown event kind")
		return
	}
	// Validate the template renders against sample data before saving.
	if strings.TrimSpace(req.Body) != "" {
		if _, err := notify.ValidateTemplate(req.Event, req.Body); err != nil {
			writeErr(w, http.StatusBadRequest, "template error: "+err.Error())
			return
		}
	}
	if err := s.store.SaveTemplate(&store.NotifyTemplate{
		Event:   req.Event,
		Body:    req.Body,
		Enabled: req.Enabled,
	}); err != nil {
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	s.applySettings() // rebuild notifier with new templates
	s.audit(r, "template.save", "template", req.Event,
		"Saved notification template "+req.Event, map[string]any{
			"event": req.Event, "enabled": req.Enabled, "custom": strings.TrimSpace(req.Body) != "",
		})
	writeJSON(w, http.StatusOK, map[string]string{"status": "ok"})
}

func (s *Server) handleDeleteTemplate(w http.ResponseWriter, r *http.Request) {
	event := chi.URLParam(r, "event")
	if err := s.store.DeleteTemplate(event); err != nil {
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	s.applySettings()
	s.audit(r, "template.delete", "template", event,
		"Deleted notification template "+event, map[string]any{"event": event})
	writeJSON(w, http.StatusOK, map[string]string{"status": "ok"})
}

type previewReq struct {
	Event string `json:"event"`
	Body  string `json:"body"`
}

func (s *Server) handlePreviewTemplate(w http.ResponseWriter, r *http.Request) {
	var req previewReq
	if err := decodeJSON(r, &req); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid request body")
		return
	}
	if !notify.IsValidEvent(req.Event) {
		writeErr(w, http.StatusBadRequest, "unknown event kind")
		return
	}
	rendered, err := notify.ValidateTemplate(req.Event, req.Body)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, map[string]string{"preview": rendered})
}

// ---- Registry credentials (P4) ----

func (s *Server) handleListCredentials(w http.ResponseWriter, r *http.Request) {
	creds, err := s.store.ListCredentials()
	if err != nil {
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	// Never return passwords; just registry + username.
	out := make([]map[string]any, 0, len(creds))
	for _, c := range creds {
		out = append(out, map[string]any{
			"id":       c.ID,
			"registry": c.Registry,
			"username": c.Username,
		})
	}
	writeJSON(w, http.StatusOK, map[string]any{"credentials": out})
}

type credentialReq struct {
	Registry string `json:"registry"`
	Username string `json:"username"`
	Password string `json:"password"`
}

// handleVerifyCredential probes the registry to report whether the given
// username/token authenticates, without storing anything. Used by the "Verify"
// button in the add-credential dialog.
func (s *Server) handleVerifyCredential(w http.ResponseWriter, r *http.Request) {
	var req credentialReq
	if err := decodeJSON(r, &req); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid request body")
		return
	}
	if strings.TrimSpace(req.Registry) == "" || req.Username == "" || req.Password == "" {
		writeErr(w, http.StatusBadRequest, "registry, username and password are required")
		return
	}
	res := verifyRegistryCredential(r.Context(), strings.TrimSpace(req.Registry), req.Username, req.Password)
	writeJSON(w, http.StatusOK, map[string]string{
		"status":  res.Status,
		"message": res.Message,
	})
}

func (s *Server) handleSaveCredential(w http.ResponseWriter, r *http.Request) {
	var req credentialReq
	if err := decodeJSON(r, &req); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid request body")
		return
	}
	if strings.TrimSpace(req.Registry) == "" || req.Username == "" || req.Password == "" {
		writeErr(w, http.StatusBadRequest, "registry, username and password are required")
		return
	}
	// Verify before storing, but only block on a *definitive* rejection. A
	// transient network error (status "unknown") must not stop the operator from
	// saving an otherwise-valid credential, so we save in that case.
	if v := verifyRegistryCredential(r.Context(), strings.TrimSpace(req.Registry), req.Username, req.Password); v.Status == credVerifyInvalid {
		writeErr(w, http.StatusBadRequest, "credential rejected by registry: "+v.Message)
		return
	}
	enc, err := s.secrets.Encrypt(req.Password)
	if err != nil {
		writeErr(w, http.StatusInternalServerError, "encrypt: "+err.Error())
		return
	}
	if err := s.store.SaveCredential(&store.RegistryCredential{
		Registry:    strings.TrimSpace(req.Registry),
		Username:    req.Username,
		PasswordEnc: enc,
	}); err != nil {
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	s.applyCredentials()
	registry := strings.TrimSpace(req.Registry)
	s.audit(r, "credential.save", "credential", registry,
		"Saved credential for "+registry, map[string]any{
			"registry": registry, "username": req.Username,
		})
	writeJSON(w, http.StatusOK, map[string]string{"status": "ok"})
}

func (s *Server) handleDeleteCredential(w http.ResponseWriter, r *http.Request) {
	id, err := strconv.ParseUint(chi.URLParam(r, "id"), 10, 64)
	if err != nil {
		writeErr(w, http.StatusBadRequest, "invalid id")
		return
	}
	credName := strconv.FormatUint(id, 10)
	if creds, err := s.store.ListCredentials(); err == nil {
		for _, c := range creds {
			if c.ID == uint(id) {
				credName = c.Registry
				break
			}
		}
	}
	if err := s.store.DeleteCredential(uint(id)); err != nil {
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	s.applyCredentials()
	s.audit(r, "credential.delete", "credential", strconv.FormatUint(id, 10),
		"Deleted credential for "+credName, map[string]any{"registry": credName})
	writeJSON(w, http.StatusOK, map[string]string{"status": "ok"})
}

// handleImportDockerCredentials reads the control-plane host's Docker config
// (~/.docker/config.json) and upserts every login that carries a usable
// username+password. Credential-helper entries (no plaintext) are skipped.
func (s *Server) handleImportDockerCredentials(w http.ResponseWriter, r *http.Request) {
	creds, err := readImportableCredentials()
	if err != nil {
		writeErr(w, http.StatusInternalServerError, "read docker config: "+err.Error())
		return
	}
	imported := 0
	for _, c := range creds {
		enc, err := s.secrets.Encrypt(c.Password)
		if err != nil {
			writeErr(w, http.StatusInternalServerError, "encrypt: "+err.Error())
			return
		}
		if err := s.store.SaveCredential(&store.RegistryCredential{
			Registry:    c.Registry,
			Username:    c.Username,
			PasswordEnc: enc,
		}); err != nil {
			writeErr(w, http.StatusInternalServerError, err.Error())
			return
		}
		imported++
	}
	if imported > 0 {
		s.applyCredentials()
	}
	s.audit(r, "credential.import", "credential", "docker-config",
		"Imported Docker config credentials", map[string]any{"imported": imported})
	writeJSON(w, http.StatusOK, map[string]any{"imported": imported})
}

// ---- Users (P4 RBAC) ----

func (s *Server) handleListUsers(w http.ResponseWriter, r *http.Request) {
	users, err := s.store.ListUsers()
	if err != nil {
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	out := make([]map[string]any, 0, len(users))
	for _, u := range users {
		out = append(out, map[string]any{"id": u.ID, "username": u.Username, "role": u.Role})
	}
	writeJSON(w, http.StatusOK, map[string]any{"users": out})
}

type createUserReq struct {
	Username string `json:"username"`
	Password string `json:"password"`
	Role     string `json:"role"`
}

func (s *Server) handleCreateUser(w http.ResponseWriter, r *http.Request) {
	var req createUserReq
	if err := decodeJSON(r, &req); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid request body")
		return
	}
	if strings.TrimSpace(req.Username) == "" || len(req.Password) < 8 {
		writeErr(w, http.StatusBadRequest, "username required and password must be at least 8 chars")
		return
	}
	if !store.IsValidRole(req.Role) {
		writeErr(w, http.StatusBadRequest, "invalid role")
		return
	}
	u, err := s.auth.CreateUser(req.Username, req.Password, req.Role)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err.Error())
		return
	}
	s.audit(r, "user.create", "user", strconv.FormatUint(uint64(u.ID), 10),
		"Created user "+u.Username, map[string]any{"username": u.Username, "role": u.Role})
	writeJSON(w, http.StatusCreated, map[string]string{"status": "ok"})
}

type roleReq struct {
	Role string `json:"role"`
}

func (s *Server) handleSetUserRole(w http.ResponseWriter, r *http.Request) {
	id, err := strconv.ParseUint(chi.URLParam(r, "id"), 10, 64)
	if err != nil {
		writeErr(w, http.StatusBadRequest, "invalid id")
		return
	}
	var req roleReq
	if err := decodeJSON(r, &req); err != nil || !store.IsValidRole(req.Role) {
		writeErr(w, http.StatusBadRequest, "invalid role")
		return
	}
	if err := s.store.SetUserRole(uint(id), req.Role); err != nil {
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	username := strconv.FormatUint(id, 10)
	if u, _ := s.store.GetUser(uint(id)); u != nil {
		username = u.Username
	}
	s.audit(r, "user.role_update", "user", strconv.FormatUint(id, 10),
		"Updated role for "+username, map[string]any{"username": username, "role": req.Role})
	writeJSON(w, http.StatusOK, map[string]string{"status": "ok"})
}

func (s *Server) handleDeleteUser(w http.ResponseWriter, r *http.Request) {
	id, err := strconv.ParseUint(chi.URLParam(r, "id"), 10, 64)
	if err != nil {
		writeErr(w, http.StatusBadRequest, "invalid id")
		return
	}
	actor := auth.UserFromContext(r.Context())
	if actor != nil && actor.ID == uint(id) {
		writeErr(w, http.StatusBadRequest, "cannot delete yourself")
		return
	}
	username := strconv.FormatUint(id, 10)
	if u, _ := s.store.GetUser(uint(id)); u != nil {
		username = u.Username
	}
	if err := s.store.DeleteUser(uint(id)); err != nil {
		writeErr(w, http.StatusInternalServerError, err.Error())
		return
	}
	s.audit(r, "user.delete", "user", strconv.FormatUint(id, 10),
		"Deleted user "+username, map[string]any{"username": username})
	writeJSON(w, http.StatusOK, map[string]string{"status": "ok"})
}

// ---- helpers ----

func boolStr(b bool) string {
	if b {
		return "true"
	}
	return "false"
}

// cleanStrings trims and drops empty entries.
func cleanStrings(in []string) []string {
	out := make([]string, 0, len(in))
	for _, s := range in {
		if t := strings.TrimSpace(s); t != "" {
			out = append(out, t)
		}
	}
	return out
}
