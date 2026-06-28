package server

import (
	"context"
	"errors"
	"net/http"
	"strings"
	"time"

	"github.com/xxllllll/dockerdog/internal/engine"
	"github.com/xxllllll/dockerdog/internal/store"
)

const (
	agentStateLocal               = "local"
	agentStateOnlineCompatible    = "online_compatible"
	agentStateUpgradeRequired     = "online_upgrade_required"
	agentStateAuthFailed          = "auth_failed"
	agentStateOffline             = "offline"
	agentStateProtocolUnsupported = "protocol_unsupported"
)

type agentCompatibility struct {
	State           string                     `json:"state"`
	Connected       bool                       `json:"connected"`
	AgentVersion    string                     `json:"agentVersion,omitempty"`
	ControlProtocol int                        `json:"controlProtocol,omitempty"`
	WorkerProtocol  int                        `json:"workerProtocol,omitempty"`
	Capabilities    []string                   `json:"capabilities,omitempty"`
	SelfUpdate      engine.AgentSelfUpdateInfo `json:"selfUpdate"`
	Message         string                     `json:"message,omitempty"`
}

func (s *Server) agentCompatibilityFor(ctx context.Context, h store.Host) agentCompatibility {
	if h.Kind == store.HostKindLocal {
		return agentCompatibility{State: agentStateLocal, Connected: true}
	}
	if strings.TrimSpace(h.Address) == "" {
		s.reg.Remove(h.ID)
		return agentCompatibility{State: agentStateOffline, Message: "agent address is empty"}
	}
	cctx, cancel := context.WithTimeout(ctx, 3*time.Second)
	defer cancel()
	rw := engine.NewRemoteWorker(h.Address, h.Token)
	hello, err := rw.ControlHello(cctx)
	if err != nil {
		s.reg.Remove(h.ID)
		return compatibilityFromError(err)
	}
	if hello.WorkerProtocol != engine.AgentWorkerProtocol {
		s.reg.Remove(h.ID)
		return compatibilityFromHello(hello, agentStateUpgradeRequired, false)
	}
	s.reg.Set(h.ID, rw)
	return compatibilityFromHello(hello, agentStateOnlineCompatible, true)
}

func compatibilityFromHello(hello engine.AgentHello, state string, connected bool) agentCompatibility {
	return agentCompatibility{
		State:           state,
		Connected:       connected,
		AgentVersion:    hello.AgentVersion,
		ControlProtocol: hello.ControlProtocol,
		WorkerProtocol:  hello.WorkerProtocol,
		Capabilities:    hello.Capabilities,
		SelfUpdate:      hello.SelfUpdate,
	}
}

func compatibilityFromError(err error) agentCompatibility {
	var httpErr *engine.AgentHTTPError
	if errors.As(err, &httpErr) {
		if httpErr.StatusCode == http.StatusUnauthorized {
			return agentCompatibility{State: agentStateAuthFailed, Message: httpErr.Error()}
		}
		if httpErr.StatusCode == http.StatusNotFound {
			return agentCompatibility{State: agentStateProtocolUnsupported, Message: httpErr.Error()}
		}
		return agentCompatibility{State: agentStateOffline, Message: httpErr.Error()}
	}
	if errors.Is(err, context.DeadlineExceeded) {
		return agentCompatibility{State: agentStateOffline, Message: "agent control probe timed out"}
	}
	return agentCompatibility{State: agentStateOffline, Message: err.Error()}
}
