// Package scheduler runs a single background job on either a cron schedule or a
// fixed poll interval. DockerDog uses it to trigger timed detection passes. It
// is reconfigurable at runtime (Settings changes) and safe to Start/Stop once.
package scheduler

import (
	"sync"
	"time"

	"github.com/robfig/cron"
)

// Scheduler runs job on a schedule. Only one of cron/interval is active at a
// time; SetCron and SetInterval swap between them. job runs in its own
// goroutine so a long pass never blocks the ticker.
type Scheduler struct {
	job func()

	mu       sync.Mutex
	cron     *cron.Cron
	ticker   *time.Ticker
	stopTick chan struct{}
	started  bool
}

// New builds a Scheduler that runs job on each tick.
func New(job func()) *Scheduler {
	return &Scheduler{job: job}
}

// Start enables the scheduler. Until a schedule is set (SetCron/SetInterval)
// nothing fires.
func (s *Scheduler) Start() {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.started = true
}

// Stop halts any active schedule.
func (s *Scheduler) Stop() {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.clearLocked()
	s.started = false
}

// SetCron switches to a cron schedule (e.g. "0 0 * * *"). Returns an error if
// the spec is invalid; in that case the previous schedule is left untouched.
func (s *Scheduler) SetCron(spec string) error {
	c := cron.New()
	if err := c.AddFunc(spec, s.runJob); err != nil {
		return err
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	s.clearLocked()
	s.cron = c
	c.Start()
	return nil
}

// SetInterval switches to a fixed poll interval.
func (s *Scheduler) SetInterval(d time.Duration) {
	if d <= 0 {
		d = time.Hour
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	s.clearLocked()
	ticker := time.NewTicker(d)
	stop := make(chan struct{})
	s.ticker = ticker
	s.stopTick = stop
	go func() {
		for {
			select {
			case <-stop:
				return
			case <-ticker.C:
				s.runJob()
			}
		}
	}()
}

// runJob runs the job in a goroutine if the scheduler is started.
func (s *Scheduler) runJob() {
	s.mu.Lock()
	started := s.started
	s.mu.Unlock()
	if started {
		go s.job()
	}
}

// clearLocked stops any active cron/ticker. Caller must hold s.mu.
func (s *Scheduler) clearLocked() {
	if s.cron != nil {
		s.cron.Stop()
		s.cron = nil
	}
	if s.ticker != nil {
		s.ticker.Stop()
		close(s.stopTick)
		s.ticker = nil
		s.stopTick = nil
	}
}
