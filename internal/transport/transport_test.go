package transport

import (
	"errors"
	"net/netip"
	"path/filepath"
	"testing"
	"time"

	"github.com/ph0ryn/echonet-cli/internal/apperr"
)

func TestMockTransportFIFO(t *testing.T) {
	m := NewMock()
	ip := netip.MustParseAddr("192.0.2.1")
	m.PushRecv(ip, EchonetPort, []byte{0x01})
	m.PushRecv(ip, EchonetPort, []byte{0x02})
	if m.IsDone() {
		t.Fatal("expected IsDone=false while queued")
	}
	p1, err := m.Recv(time.Second)
	if err != nil || p1 == nil || p1.Bytes[0] != 0x01 {
		t.Fatalf("unexpected p1: %+v %v", p1, err)
	}
	p2, err := m.Recv(time.Second)
	if err != nil || p2 == nil || p2.Bytes[0] != 0x02 {
		t.Fatalf("unexpected p2: %+v %v", p2, err)
	}
	if !m.IsDone() {
		t.Fatal("expected IsDone=true after draining")
	}
}

func TestRoutedSourceIPv4ForMulticast(t *testing.T) {
	got, err := RoutedSourceIPv4(MulticastAddr)
	if err != nil {
		t.Skipf("no route to multicast address in this environment: %v", err)
	}
	if !got.Is4() || !got.IsValid() {
		t.Fatalf("got %v, want a valid IPv4 source address", got)
	}
}

func TestLockPathOverride(t *testing.T) {
	t.Setenv("ENL_LOCK_PATH", "/tmp/enl-custom-test.lock")
	if got := LockPath(); got != "/tmp/enl-custom-test.lock" {
		t.Fatalf("got %q, want /tmp/enl-custom-test.lock", got)
	}
}

func TestAcquireLockBusyAndRelease(t *testing.T) {
	path := filepath.Join(t.TempDir(), "test.lock")
	holder, err := acquireLock(path, time.Second)
	if err != nil {
		t.Fatalf("initial acquireLock failed: %v", err)
	}

	// While held, a short timeout must fail with Network (exit 5).
	_, err = acquireLock(path, 50*time.Millisecond)
	var appErr *apperr.AppError
	if !errors.As(err, &appErr) || appErr.ExitCode() != 5 {
		t.Fatalf("expected Network error (exit 5), got %v", err)
	}

	// Releasing concurrently allows a waiting acquirer to succeed.
	go func() {
		time.Sleep(60 * time.Millisecond)
		_ = releaseLock(holder)
	}()
	acquired, err := acquireLock(path, 2*time.Second)
	if err != nil {
		t.Fatalf("acquireLock after release failed: %v", err)
	}
	_ = releaseLock(acquired)
}
