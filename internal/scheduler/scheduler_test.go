package scheduler

import (
	"sync/atomic"
	"testing"
	"time"
)

// TestIntervalFires verifies the interval scheduler runs the job repeatedly
// once started, and stops firing after Stop.
func TestIntervalFires(t *testing.T) {
	var count int32
	s := New(func() { atomic.AddInt32(&count, 1) })
	s.Start()
	s.SetInterval(20 * time.Millisecond)

	time.Sleep(110 * time.Millisecond)
	s.Stop()
	got := atomic.LoadInt32(&count)
	if got < 3 {
		t.Fatalf("expected job to fire at least 3 times, got %d", got)
	}

	// After Stop, no more firings.
	after := atomic.LoadInt32(&count)
	time.Sleep(60 * time.Millisecond)
	if atomic.LoadInt32(&count) != after {
		t.Fatalf("job fired after Stop: before=%d after=%d", after, atomic.LoadInt32(&count))
	}
}

// TestNotStartedDoesNotFire verifies that setting a schedule without Start
// produces no firings (Start gates execution).
func TestNotStartedDoesNotFire(t *testing.T) {
	var count int32
	s := New(func() { atomic.AddInt32(&count, 1) })
	// No Start().
	s.SetInterval(20 * time.Millisecond)
	time.Sleep(80 * time.Millisecond)
	s.Stop()
	if c := atomic.LoadInt32(&count); c != 0 {
		t.Fatalf("expected 0 firings before Start, got %d", c)
	}
}

// TestInvalidCronLeavesScheduleUntouched verifies SetCron returns an error for
// a bad spec without disturbing an existing interval schedule.
func TestInvalidCronLeavesScheduleUntouched(t *testing.T) {
	var count int32
	s := New(func() { atomic.AddInt32(&count, 1) })
	s.Start()
	s.SetInterval(20 * time.Millisecond)

	if err := s.SetCron("not a cron spec"); err == nil {
		t.Fatal("expected error for invalid cron spec")
	}
	// Interval should still be active.
	time.Sleep(80 * time.Millisecond)
	s.Stop()
	if c := atomic.LoadInt32(&count); c < 2 {
		t.Fatalf("interval schedule should survive invalid SetCron, got %d firings", c)
	}
}
