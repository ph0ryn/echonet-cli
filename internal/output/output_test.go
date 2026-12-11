package output

import (
	"encoding/json"
	"net/netip"
	"testing"

	"github.com/ph0ryn/echonet-cli/internal/codec"
	"github.com/ph0ryn/echonet-cli/internal/spec"
)

func TestSchemaForEveryTargetIsDraft202012(t *testing.T) {
	for _, target := range SchemaTargets {
		s, ok, err := SchemaFor(target)
		if err != nil || !ok {
			t.Fatalf("SchemaFor(%q) failed: ok=%v err=%v", target, ok, err)
		}
		if s["$schema"] != draft202012 {
			t.Errorf("target %q: got $schema=%v, want %s", target, s["$schema"], draft202012)
		}
	}
	if _, ok, err := SchemaFor("nope"); err != nil || ok {
		t.Fatalf("expected unknown target to return ok=false, got ok=%v err=%v", ok, err)
	}
}

func TestPropertyOutputEmptyEDTOmitsValue(t *testing.T) {
	p := NewPropertyOutput(0x80, nil, "on", true)
	b, err := json.Marshal(p)
	if err != nil {
		t.Fatalf("marshal failed: %v", err)
	}
	var m map[string]any
	if err := json.Unmarshal(b, &m); err != nil {
		t.Fatalf("unmarshal failed: %v", err)
	}
	if _, exists := m["value"]; exists {
		t.Fatalf("empty EDT must omit value key, got %s", string(b))
	}
}

func TestFrameOutputAndPropInfo(t *testing.T) {
	src := netip.MustParseAddr("192.168.1.10")
	f := codec.StandardFrame(0x1234, codec.EOJ{0x01, 0x30, 0x01}, codec.ControllerEOJ, codec.ESVGetRes, []codec.Property{
		{EPC: 0x80, EDT: []byte{0x30}},
		{EPC: 0xB3, EDT: []byte{25}},
	})
	out := FrameOutputFromFrame(f, &src)
	if out.SrcIP != "192.168.1.10" || out.Properties[0].Value != "on" || out.Properties[1].Value != 25 {
		t.Fatalf("unexpected FrameOutput: %+v", out)
	}

	p := spec.Lookup(spec.ClassAirConditioner, 0xB3)
	info := PropInfoFromSpec(p)
	if info.Name != "temperature_setting" || info.ValueType != "u8" {
		t.Fatalf("unexpected PropInfo: %+v", info)
	}
	rng, ok := info.Allowed.(RangeAllowed)
	if !ok || rng.Min != 0 || rng.Max != 50 {
		t.Fatalf("unexpected Allowed: %+v", info.Allowed)
	}
}
