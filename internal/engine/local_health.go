package engine

import (
	"context"
	"fmt"
	"strings"

	mobycontainer "github.com/moby/moby/api/types/container"
	mobyclient "github.com/moby/moby/client"
)

// localWorker implements HealthChecker and Rollbacker (P4) in addition to
// Worker. Health uses a direct moby inspect; Rollback re-tags the previous
// image to the container's reference and reuses the proven update path to
// recreate the container on the old image.
//
// These satisfy the optional engine.HealthChecker / engine.Rollbacker
// interfaces, so the orchestrator's post-update health-check + rollback (P4)
// works for the local host. Remote hosts get the same via the agent's
// /agent/v1/{health,rollback} endpoints (remoteWorker).

// mobyClient lazily builds a moby client from the environment (same config the
// watchtower client uses).
func (w *localWorker) mobyClient() (*mobyclient.Client, error) {
	if w.moby != nil {
		return w.moby, nil
	}
	cli, err := mobyclient.New(mobyclient.FromEnv, mobyclient.WithAPIVersionNegotiation())
	if err != nil {
		return nil, err
	}
	w.moby = cli
	return cli, nil
}

// Health reports the container's health classification for post-update gating.
func (w *localWorker) Health(ctx context.Context, name string) (Health, error) {
	cli, err := w.mobyClient()
	if err != nil {
		return HealthUnknown, err
	}
	id, err := w.containerID(ctx, cli, name)
	if err != nil {
		return HealthUnknown, err
	}
	res, err := cli.ContainerInspect(ctx, id, mobyclient.ContainerInspectOptions{})
	if err != nil {
		return HealthUnknown, err
	}
	st := res.Container.State
	if st == nil {
		return HealthUnknown, nil
	}
	if !st.Running {
		return HealthStopped, nil
	}
	// Running. If a healthcheck is defined, honour it; else "running, no check".
	if st.Health != nil {
		switch st.Health.Status {
		case mobycontainer.Healthy:
			return HealthHealthy, nil
		case mobycontainer.Unhealthy:
			return HealthUnhealthy, nil
		case mobycontainer.Starting:
			return HealthUnknown, nil // still starting; caller keeps polling
		}
	}
	return HealthRunningNoCheck, nil
}

// Rollback re-pins the container to a previous image and recreates it.
// prevImageRef is the previous image ID/digest captured before the update.
//
// Strategy: tag the previous image with the container's current image
// reference, so the locally-resolved "name:tag" now points back to the old
// image, then run a watchtower update pass — which detects the running
// container differs from the (now old) local image and recreates it on the old
// image. This reuses the proven stop/recreate path rather than reimplementing
// container recreation.
func (w *localWorker) Rollback(ctx context.Context, name, prevImageRef string) error {
	if prevImageRef == "" {
		return fmt.Errorf("no previous image recorded; cannot roll back %s", name)
	}
	cli, err := w.mobyClient()
	if err != nil {
		return err
	}
	id, err := w.containerID(ctx, cli, name)
	if err != nil {
		return err
	}
	res, err := cli.ContainerInspect(ctx, id, mobyclient.ContainerInspectOptions{})
	if err != nil {
		return err
	}
	imageRef := res.Container.Config.Image // e.g. "nginx:latest"
	if imageRef == "" {
		return fmt.Errorf("container %s has no image reference", name)
	}
	// Re-tag the previous image to the container's reference so the next update
	// pass recreates from the old image.
	if _, err := cli.ImageTag(ctx, mobyclient.ImageTagOptions{Source: prevImageRef, Target: imageRef}); err != nil {
		return fmt.Errorf("retag %s -> %s: %w", prevImageRef, imageRef, err)
	}
	// Recreate using the now-old local image.
	res2, err := w.Update(ctx, name)
	if err != nil {
		return err
	}
	if res2.Result == ResultFailed {
		return fmt.Errorf("rollback recreate failed: %s", res2.Message)
	}
	return nil
}

// containerID resolves a container name to its ID via moby (tolerating the
// leading "/" docker prefix).
func (w *localWorker) containerID(ctx context.Context, cli *mobyclient.Client, name string) (string, error) {
	list, err := cli.ContainerList(ctx, mobyclient.ContainerListOptions{All: true})
	if err != nil {
		return "", err
	}
	for _, c := range list.Items {
		for _, n := range c.Names {
			if strings.TrimPrefix(n, "/") == strings.TrimPrefix(name, "/") {
				return c.ID, nil
			}
		}
	}
	return "", fmt.Errorf("container %q not found", name)
}

// ensure localWorker satisfies the optional capability interfaces.
var (
	_ HealthChecker = (*localWorker)(nil)
	_ Rollbacker    = (*localWorker)(nil)
)
