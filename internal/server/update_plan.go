package server

import (
	"context"
	"fmt"
	"time"

	"github.com/xxllllll/dockerdog/internal/engine"
)

// PlanUpdates builds a read-only update preflight plan. It intentionally does
// not reuse detectHostLocked because that path writes cache/history, emits SSE,
// and may apply auto-updates.
func (o *Orchestrator) PlanUpdates(ctx context.Context, hostID uint, names []string) (UpdatePlanResponse, error) {
	if !o.tryLock() {
		return UpdatePlanResponse{}, ErrBusy
	}
	defer o.unlock()

	pol := o.loadPolicy()
	scopes, err := o.credentialScopes()
	if err != nil {
		return UpdatePlanResponse{}, err
	}
	resp := UpdatePlanResponse{GeneratedAt: time.Now()}
	if hostID == 0 {
		for _, id := range o.reg.HostIDs() {
			items, err := o.planHost(ctx, id, nil, pol, scopes)
			if err != nil {
				continue
			}
			resp.Items = append(resp.Items, items...)
		}
	} else {
		items, err := o.planHost(ctx, hostID, names, pol, scopes)
		if err != nil {
			return UpdatePlanResponse{}, err
		}
		resp.Items = items
	}
	resp.Summary = summarizePlan(resp.Items)
	return resp, nil
}

func (o *Orchestrator) planHost(
	ctx context.Context,
	hostID uint,
	names []string,
	pol policy,
	credentialScopes []string,
) ([]UpdatePlanItem, error) {
	w, ok := o.reg.Worker(hostID)
	if !ok {
		return nil, fmt.Errorf("host %d not connected", hostID)
	}
	views, err := w.List(ctx)
	if err != nil {
		return nil, err
	}
	viewByName := make(map[string]engine.ContainerView, len(views))
	for _, v := range views {
		viewByName[v.Name] = v
	}
	results, err := w.Detect(ctx, names)
	if err != nil {
		return nil, err
	}

	windowOpen := maintenanceWindowOpen(pol.windows, time.Now())
	hostName := o.hostName(hostID)
	_, healthOK := w.(engine.HealthChecker)
	_, rollbackOK := w.(engine.Rollbacker)
	items := make([]UpdatePlanItem, 0, len(results))
	for _, r := range results {
		v := viewByName[r.Name]
		item := o.planItem(hostID, hostName, v, r, pol, windowOpen, credentialScopes)
		item.HealthCheckAvailable = healthOK
		item.RollbackSupported = rollbackOK
		if pol.healthCheck && !healthOK {
			item.Warnings = append(item.Warnings, "health check is enabled but this worker cannot report health")
		}
		if pol.healthCheck && !rollbackOK {
			item.Warnings = append(item.Warnings, "health check is enabled but this worker cannot roll back")
		}
		items = append(items, item)
	}
	return items, nil
}

func (o *Orchestrator) planItem(
	hostID uint,
	hostName string,
	v engine.ContainerView,
	r engine.DetectResult,
	pol policy,
	windowOpen bool,
	credentialScopes []string,
) UpdatePlanItem {
	imageName, imageTag := v.ImageName, v.ImageTag
	if imageName == "" {
		imageName = r.ImageName
	}
	auto := o.autoUpdateEnabled(hostID, r.Name, v.LabelEnabled)
	item := UpdatePlanItem{
		HostID:                  hostID,
		HostName:                hostName,
		ContainerName:           r.Name,
		ComposeProject:          v.ComposeProject,
		ComposeService:          v.ComposeService,
		ImageName:               imageName,
		ImageTag:                imageTag,
		CurrentDigest:           firstNonEmpty(r.CurrentDigest, v.CurrentDigest),
		UpdateAvailable:         r.UpdateAvailable && r.Error == "",
		AutoUpdate:              auto,
		LabelEnabled:            v.LabelEnabled,
		ApprovalRequired:        pol.approvalRequired,
		InsideMaintenanceWindow: windowOpen,
		HealthCheckEnabled:      pol.healthCheck,
		CredentialStatus:        credentialStatus(imageRef(imageName, imageTag), credentialScopes),
		Error:                   r.Error,
	}
	item.Decision = planDecision(item, auto, pol.approvalRequired, windowOpen)
	return item
}

func planDecision(item UpdatePlanItem, auto, approvalRequired, windowOpen bool) string {
	switch {
	case item.Error != "":
		return PlanDecisionDetectFailed
	case !item.UpdateAvailable:
		return PlanDecisionNoUpdate
	case !auto:
		return PlanDecisionManualAvailable
	case approvalRequired:
		return PlanDecisionPendingApproval
	case !windowOpen:
		return PlanDecisionDeferredWindow
	default:
		return PlanDecisionAutoUpdateNow
	}
}

func (o *Orchestrator) credentialScopes() ([]string, error) {
	creds, err := o.store.ListCredentials()
	if err != nil {
		return nil, err
	}
	scopes := make([]string, 0, len(creds))
	for _, c := range creds {
		scopes = append(scopes, c.Registry)
	}
	return scopes, nil
}

func credentialStatus(imageName string, scopes []string) string {
	if imageName == "" {
		return CredentialStatusUnknown
	}
	if _, _, err := engine.NormalizeImageRef(imageName); err != nil {
		return CredentialStatusUnknown
	}
	if _, ok := engine.MatchingCredentialScope(scopes, imageName); ok {
		return CredentialStatusConfigured
	}
	return CredentialStatusNotConfigured
}

func summarizePlan(items []UpdatePlanItem) UpdatePlanSummary {
	s := UpdatePlanSummary{Total: len(items)}
	for _, item := range items {
		if item.UpdateAvailable {
			s.Updates++
		}
		switch item.Decision {
		case PlanDecisionAutoUpdateNow:
			s.AutoUpdateNow++
		case PlanDecisionPendingApproval:
			s.PendingApproval++
		case PlanDecisionDeferredWindow:
			s.DeferredWindow++
		case PlanDecisionDetectFailed:
			s.DetectFailed++
		}
	}
	return s
}

func imageRef(name, tag string) string {
	if name == "" || tag == "" {
		return name
	}
	return name + ":" + tag
}

func firstNonEmpty(values ...string) string {
	for _, v := range values {
		if v != "" {
			return v
		}
	}
	return ""
}
