// Package apperr defines the single application error type and maps ErrKind
// to process exit codes (0..5) in one place.
package apperr

import "fmt"

// Kind categorizes failures and determines the process exit code.
type Kind string

const (
	KindUsage          Kind = "usage"
	KindArgument       Kind = "argument"
	KindTimeout        Kind = "timeout"
	KindDeviceRejected Kind = "device_rejected"
	KindNetwork        Kind = "network"
)

// ExitCode returns the documented CLI exit code for k.
func (k Kind) ExitCode() int {
	switch k {
	case KindUsage:
		return 1
	case KindArgument:
		return 2
	case KindTimeout:
		return 3
	case KindDeviceRejected:
		return 4
	case KindNetwork:
		return 5
	default:
		return 5
	}
}

// AppError is the structured error returned by commands and transport.
type AppError struct {
	Kind    Kind
	Detail  string
	Context any
}

func (e *AppError) Error() string {
	return fmt.Sprintf("%s: %s", e.Kind, e.Detail)
}

func (e *AppError) ExitCode() int {
	return e.Kind.ExitCode()
}

func (e *AppError) WithContext(ctx any) *AppError {
	e.Context = ctx
	return e
}

func New(kind Kind, detail string) *AppError {
	return &AppError{Kind: kind, Detail: detail}
}

func Usage(detail string) *AppError          { return New(KindUsage, detail) }
func Argument(detail string) *AppError       { return New(KindArgument, detail) }
func Timeout(detail string) *AppError        { return New(KindTimeout, detail) }
func DeviceRejected(detail string) *AppError { return New(KindDeviceRejected, detail) }
func Network(detail string) *AppError        { return New(KindNetwork, detail) }
