package main

import (
	"bytes"
	"encoding/json"
	"testing"
)

func TestSchemaTargetsAndDraft202012(t *testing.T) {
	var stdout, stderr bytes.Buffer
	code := run([]string{"schema"}, &stdout, &stderr)
	if code != 0 || stderr.Len() != 0 {
		t.Fatalf("schema list failed: code=%d stderr=%s", code, stderr.String())
	}
	var list struct {
		Targets []string `json:"targets"`
	}
	if err := json.Unmarshal(stdout.Bytes(), &list); err != nil {
		t.Fatalf("invalid JSON: %v", err)
	}
	if len(list.Targets) != 8 {
		t.Fatalf("expected 8 schema targets, got %v", list.Targets)
	}

	stdout.Reset()
	code = run([]string{"schema", "error"}, &stdout, &stderr)
	if code != 0 {
		t.Fatalf("schema error failed: code=%d stderr=%s", code, stderr.String())
	}
	var doc map[string]any
	if err := json.Unmarshal(stdout.Bytes(), &doc); err != nil {
		t.Fatalf("invalid schema JSON: %v", err)
	}
	if doc["$schema"] != "https://json-schema.org/draft/2020-12/schema" {
		t.Fatalf("unexpected $schema: %v", doc["$schema"])
	}
}

func TestArgumentAndUsageExitCodes(t *testing.T) {
	// Missing required EPC on `get` -> exit 2 + single-line stderr JSON.
	var stdout, stderr bytes.Buffer
	code := run([]string{"get", "192.168.1.10", "013001"}, &stdout, &stderr)
	if code != 2 || stdout.Len() != 0 {
		t.Fatalf("expected exit 2 and empty stdout, got code=%d stdout=%q stderr=%q", code, stdout.String(), stderr.String())
	}
	var env struct {
		Error struct {
			Kind string `json:"kind"`
		} `json:"error"`
	}
	if err := json.Unmarshal(stderr.Bytes(), &env); err != nil || env.Error.Kind != "argument" {
		t.Fatalf("expected argument error JSON, got %q", stderr.String())
	}

	// Unknown schema target -> exit 1 (usage).
	stdout.Reset()
	stderr.Reset()
	code = run([]string{"schema", "bogus"}, &stdout, &stderr)
	if code != 1 || stdout.Len() != 0 {
		t.Fatalf("expected exit 1, got code=%d stderr=%q", code, stderr.String())
	}
}

func TestHelpExitsZero(t *testing.T) {
	var stdout, stderr bytes.Buffer
	code := run([]string{"--help"}, &stdout, &stderr)
	if code != 0 || stderr.Len() != 0 || stdout.Len() == 0 {
		t.Fatalf("--help failed: code=%d stderr=%q", code, stderr.String())
	}
}
