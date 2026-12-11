//go:build windows

package transport

import (
	"fmt"
	"syscall"

	"golang.org/x/sys/windows"
)

func listenerBindAddr() string {
	return fmt.Sprintf("0.0.0.0:%d", EchonetPort)
}

func socketControl(_ bool) func(_, _ string, c syscall.RawConn) error {
	return func(_, _ string, c syscall.RawConn) error {
		var ctrlErr error
		if err := c.Control(func(fd uintptr) {
			if err := windows.SetsockoptInt(windows.Handle(fd), windows.SOL_SOCKET, windows.SO_REUSEADDR, 1); err != nil {
				ctrlErr = err
			}
		}); err != nil {
			return err
		}
		return ctrlErr
	}
}
