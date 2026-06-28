package agent

import (
	"context"
	"errors"
	"strings"
	"sync"
	"time"

	"github.com/xxllllll/dockerdog/internal/engine"
)

type SelfUpdater interface {
	Info() engine.AgentSelfUpdateInfo
	Start(context.Context, engine.AgentSelfUpdateRequest) (engine.AgentSelfUpdateResponse, error)
	Status() engine.AgentUpdateStatus
}

type workerSelfUpdater struct {
	worker        engine.Worker
	containerName string

	mu     sync.Mutex
	status engine.AgentUpdateStatus
}

func newWorkerSelfUpdater(worker engine.Worker, containerName string) SelfUpdater {
	name := strings.TrimSpace(containerName)
	u := &workerSelfUpdater{
		worker:        worker,
		containerName: name,
		status:        engine.AgentUpdateStatus{State: "idle"},
	}
	return u
}

func (u *workerSelfUpdater) Info() engine.AgentSelfUpdateInfo {
	return engine.AgentSelfUpdateInfo{
		Supported:     u.containerName != "",
		ContainerName: u.containerName,
	}
}

func (u *workerSelfUpdater) Start(
	_ context.Context,
	req engine.AgentSelfUpdateRequest,
) (engine.AgentSelfUpdateResponse, error) {
	name := strings.TrimSpace(req.ContainerName)
	if name == "" {
		name = u.containerName
	}
	if u.containerName == "" || name != u.containerName {
		return engine.AgentSelfUpdateResponse{}, errors.New("agent self-update container is not configured")
	}
	op := "agent-update-" + time.Now().UTC().Format("20060102T150405.000000000")
	u.setStatus(engine.AgentUpdateStatus{OperationID: op, State: "accepted", TargetVersion: req.TargetImage})
	go u.run(op, name, req.TargetImage)
	return engine.AgentSelfUpdateResponse{
		Accepted:    true,
		OperationID: op,
		State:       "accepted",
		Message:     "agent self-update accepted",
	}, nil
}

func (u *workerSelfUpdater) Status() engine.AgentUpdateStatus {
	u.mu.Lock()
	defer u.mu.Unlock()
	return u.status
}

func (u *workerSelfUpdater) run(op, name, target string) {
	u.setStatus(engine.AgentUpdateStatus{OperationID: op, State: "updating", TargetVersion: target})
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Minute)
	defer cancel()
	res, err := u.worker.Update(ctx, name)
	if err != nil {
		u.setStatus(engine.AgentUpdateStatus{OperationID: op, State: "failed", TargetVersion: target, Message: err.Error()})
		return
	}
	u.setStatus(engine.AgentUpdateStatus{
		OperationID:   op,
		State:         string(res.Result),
		FromVersion:   res.FromDigest,
		TargetVersion: target,
		Message:       res.Message,
	})
}

func (u *workerSelfUpdater) setStatus(status engine.AgentUpdateStatus) {
	u.mu.Lock()
	u.status = status
	u.mu.Unlock()
}
