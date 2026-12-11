package codec

import (
	"bytes"
	"testing"
)

func TestStandardRoundTrip(t *testing.T) {
	raw := []byte{
		0x10, 0x81,
		0x12, 0x34,
		0x05, 0xFF, 0x01,
		0x01, 0x30, 0x01,
		0x72,
		0x02,
		0x80, 0x01, 0x30,
		0xB3, 0x01, 0x19,
	}
	frame, err := Parse(raw)
	if err != nil {
		t.Fatalf("Parse failed: %v", err)
	}
	if !frame.IsStandardFormat() || frame.Kind != EdataStandard {
		t.Fatalf("unexpected frame kind: %+v", frame)
	}
	if frame.TID != 0x1234 || frame.SEOJ != ControllerEOJ || frame.DEOJ != (EOJ{0x01, 0x30, 0x01}) || frame.ESV != ESVGetRes {
		t.Fatalf("header mismatch: %+v", frame)
	}
	if len(frame.Props) != 2 {
		t.Fatalf("expected 2 props, got %d", len(frame.Props))
	}
	if got := frame.Build(); !bytes.Equal(got, raw) {
		t.Fatalf("round-trip mismatch:\n got: %x\nwant: %x", got, raw)
	}
}

func TestSetGetRoundTrip(t *testing.T) {
	raw := []byte{
		0x10, 0x81,
		0xAB, 0xCD,
		0x05, 0xFF, 0x01,
		0x01, 0x30, 0x01,
		0x6E, // SetGet
		0x01, 0x80, 0x01, 0x30,
		0x02, 0x80, 0x00, 0xB3, 0x00,
	}
	frame, err := Parse(raw)
	if err != nil {
		t.Fatalf("Parse failed: %v", err)
	}
	if frame.Kind != EdataSetGet {
		t.Fatalf("expected EdataSetGet, got %v", frame.Kind)
	}
	if len(frame.SetProps) != 1 || len(frame.GetProps) != 2 {
		t.Fatalf("unexpected SetGet prop counts: %d / %d", len(frame.SetProps), len(frame.GetProps))
	}
	if got := frame.Build(); !bytes.Equal(got, raw) {
		t.Fatalf("round-trip mismatch:\n got: %x\nwant: %x", got, raw)
	}
}

func TestArbitraryAndUnknownEHD2RoundTrip(t *testing.T) {
	arb := []byte{0x10, 0x82, 0x00, 0x42, 0xDE, 0xAD, 0xBE, 0xEF}
	frame, err := Parse(arb)
	if err != nil {
		t.Fatalf("Parse arbitrary failed: %v", err)
	}
	if frame.Kind != EdataArbitrary || frame.TID != 0x0042 {
		t.Fatalf("unexpected arbitrary frame: %+v", frame)
	}
	if got := frame.Build(); !bytes.Equal(got, arb) {
		t.Fatalf("arbitrary round-trip mismatch: %x != %x", got, arb)
	}

	unk := []byte{0x10, 0x99, 0x01, 0x02, 0x03}
	frame, err = Parse(unk)
	if err != nil {
		t.Fatalf("Parse unknown EHD2 failed: %v", err)
	}
	if frame.Kind != EdataUnknown {
		t.Fatalf("expected EdataUnknown, got %v", frame.Kind)
	}
	if got := frame.Build(); !bytes.Equal(got, unk) {
		t.Fatalf("unknown EHD2 round-trip mismatch: %x != %x", got, unk)
	}
}

func TestUnknownESVRoundTripAndAll256Values(t *testing.T) {
	for i := 0; i < 256; i++ {
		esv := ESV(i)
		if byte(esv) != byte(i) {
			t.Fatalf("ESV round-trip failed for %d", i)
		}
		if esv.IsSetGet() {
			continue
		}
		raw := []byte{0x10, 0x81, 0x00, 0x01, 0x05, 0xFF, 0x01, 0x01, 0x30, 0x01, byte(i), 0x00}
		f, err := Parse(raw)
		if err != nil {
			t.Fatalf("Parse failed for ESV 0x%02X: %v", i, err)
		}
		if !bytes.Equal(f.Build(), raw) {
			t.Fatalf("Build mismatch for ESV 0x%02X", i)
		}
	}
	if ESVInfC.IsResponse() {
		t.Fatalf("INFC must not be treated as a response ESV")
	}
}

func TestMalformedFramesRejected(t *testing.T) {
	cases := [][]byte{
		{},
		{0x10},
		{0x11, 0x81, 0x00, 0x01, 0x05, 0xFF, 0x01, 0x01, 0x30, 0x01, 0x62, 0x00}, // bad EHD1
		{0x10, 0x81, 0x00, 0x01}, // short standard
		{0x10, 0x82, 0x00},       // short arbitrary
		{0x10, 0x81, 0x00, 0x01, 0x05, 0xFF, 0x01, 0x01, 0x30, 0x01, 0x62, 0x01},                   // missing prop
		{0x10, 0x81, 0x00, 0x01, 0x05, 0xFF, 0x01, 0x01, 0x30, 0x01, 0x62, 0x01, 0x80, 0x02, 0x30}, // truncated EDT
		{0x10, 0x81, 0x00, 0x01, 0x05, 0xFF, 0x01, 0x01, 0x30, 0x01, 0x62, 0x00, 0xFF},             // trailing byte
	}
	for idx, tc := range cases {
		if _, err := Parse(tc); err == nil {
			t.Errorf("case %d (%x): expected error, got nil", idx, tc)
		}
	}
}

func TestValidatePropertiesLimits(t *testing.T) {
	tooMany := make([]Property, 256)
	if err := ValidateProperties(tooMany); err == nil {
		t.Fatal("expected error for 256 properties")
	}
	tooLong := []Property{{EPC: 0x80, EDT: make([]byte, 256)}}
	if err := ValidateProperties(tooLong); err == nil {
		t.Fatal("expected error for 256-byte EDT")
	}
}

func TestParsers(t *testing.T) {
	eoj, err := ParseEOJ("0x013001")
	if err != nil || eoj != (EOJ{0x01, 0x30, 0x01}) {
		t.Fatalf("ParseEOJ failed: %v %v", eoj, err)
	}
	epc, err := ParseEPC("0X80")
	if err != nil || epc != 0x80 {
		t.Fatalf("ParseEPC failed: %v %v", epc, err)
	}
	esv, err := ParseESV("SetC")
	if err != nil || esv != ESVSetC {
		t.Fatalf("ParseESV name failed: %v %v", esv, err)
	}
	esv, err = ParseESV("62")
	if err != nil || esv != ESVGet {
		t.Fatalf("ParseESV hex failed: %v %v", esv, err)
	}
}
