//go:build windows

package transport

import (
	"errors"
	"fmt"
	"os"
	"time"

	"github.com/ph0ryn/echonet-cli/internal/apperr"
	"golang.org/x/sys/windows"
)

func acquireLock(path string, timeout time.Duration) (*os.File, error) {
	f, err := os.OpenFile(path, os.O_CREATE|os.O_WRONLY, 0o600)
	if err != nil {
		return nil, apperr.Network(fmt.Sprintf("open lock file %s failed: %v", path, err))
	}
	started := time.Now()
	for {
		var ol windows.Overlapped
		err := windows.LockFileEx(
			windows.Handle(f.Fd()),
			windows.LOCKFILE_EXCLUSIVE_LOCK|windows.LOCKFILE_FAIL_IMMEDIATELY,
			0, 1, 0, &ol,
		)
		if err == nil {
			return f, nil
		}
		if errors.Is(err, windows.ERROR_LOCK_VIOLATION) {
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
	var ol windows.Overlapped
	_ = windows.UnlockFileEx(windows.Handle(f.Fd()), 0, 1, 0, &ol)
	return f.Close()
}
