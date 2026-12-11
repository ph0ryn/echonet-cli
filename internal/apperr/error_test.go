package apperr

import "testing"

func TestExitCodeMapping(t *testing.T) {
	cases := []struct {
		kind Kind
		code int
	}{
		{KindUsage, 1},
		{KindArgument, 2},
		{KindTimeout, 3},
		{KindDeviceRejected, 4},
		{KindNetwork, 5},
	}
	for _, tc := range cases {
		if got := tc.kind.ExitCode(); got != tc.code {
			t.Errorf("kind %q: got exit %d, want %d", tc.kind, got, tc.code)
		}
		if got := New(tc.kind, "x").ExitCode(); got != tc.code {
			t.Errorf("AppError(%q): got exit %d, want %d", tc.kind, got, tc.code)
		}
	}
}
