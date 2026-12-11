//go:build unix && !darwin

package transport

import (
	"fmt"
	"syscall"

	"golang.org/x/sys/unix"
)

func listenerBindAddr() string {
	return fmt.Sprintf("%s:%d", MulticastAddr, EchonetPort)
}

func socketControl(_ bool) func(_, _ string, c syscall.RawConn) error {
	return func(_, _ string, c syscall.RawConn) error {
		var ctrlErr error
		if err := c.Control(func(fd uintptr) {
			if err := unix.SetsockoptInt(int(fd), unix.SOL_SOCKET, unix.SO_REUSEADDR, 1); err != nil {
				ctrlErr = err
			}
		}); err != nil {
			return err
		}
		return ctrlErr
	}
}
