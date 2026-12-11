//go:build unix

package transport

import (
	"errors"
	"fmt"
	"os"
	"time"

	"github.com/ph0ryn/echonet-cli/internal/apperr"
	"golang.org/x/sys/unix"
)

func acquireLock(path string, timeout time.Duration) (*os.File, error) {
	f, err := os.OpenFile(path, os.O_CREATE|os.O_WRONLY, 0o600)
	if err != nil {
		return nil, apperr.Network(fmt.Sprintf("open lock file %s failed: %v", path, err))
	}
	started := time.Now()
	for {
		err := unix.Flock(int(f.Fd()), unix.LOCK_EX|unix.LOCK_NB)
		if err == nil {
			return f, nil
		}
		if errors.Is(err, unix.EWOULDBLOCK) || errors.Is(err, unix.EAGAIN) {
			elapsed := time.Since(started)
			if elapsed >= timeout {
				_ = f.Close()
				return nil, apperr.Network(fmt.Sprintf("lock file %s is busy: timed out after %v waiting for the lock", path, timeout))
			}
			remaining := timeout - elapsed
			sleep := lockRetryInterval
			if remaining < sleep {
				sleep = remaining
			}
			time.Sleep(sleep)
			continue
		}
		_ = f.Close()
		return nil, apperr.Network(fmt.Sprintf("lock file %s failed: %v", path, err))
	}
}

func releaseLock(f *os.File) error {
	_ = unix.Flock(int(f.Fd()), unix.LOCK_UN)
	return f.Close()
}
