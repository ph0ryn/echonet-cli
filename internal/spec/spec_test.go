package spec

import (
	"bytes"
	"testing"
)

func TestLookupClassScoping(t *testing.T) {
	// Super Class 0x80 works for any class.
	otherClass := EOJClass{0x02, 0x90} // lighting
	if p := Lookup(otherClass, 0x80); p == nil || p.Name != "operation_status" {
		t.Fatalf("expected operation_status for lighting 0x80, got %+v", p)
	}
	// Air conditioner 0xB0 is operation_mode, but lighting 0xB0 must not match AC.
	if p := Lookup(ClassAirConditioner, 0xB0); p == nil || p.Name != "operation_mode" {
		t.Fatalf("expected operation_mode for AC 0xB0, got %+v", p)
	}
	if p := Lookup(otherClass, 0xB0); p != nil {
		t.Fatalf("lighting 0xB0 must not match AC spec, got %+v", p)
	}
	// Super class 0x83 is identification_number; 0x88 is fault_status.
	if p := Lookup(SuperClass, 0x83); p == nil || p.Name != "identification_number" {
		t.Fatalf("expected identification_number for 0x83, got %+v", p)
	}
	if p := Lookup(SuperClass, 0x88); p == nil || p.Name != "fault_status" {
		t.Fatalf("expected fault_status for 0x88, got %+v", p)
	}
}

func TestDecodeAndEncode(t *testing.T) {
	if v, ok := DecodeValue(ClassAirConditioner, 0x80, []byte{0x30}); !ok || v != "on" {
		t.Fatalf("expected on, got %v (%v)", v, ok)
	}
	if v, ok := DecodeValue(ClassAirConditioner, 0xB0, []byte{0x42}); !ok || v != "cool" {
		t.Fatalf("expected cool, got %v (%v)", v, ok)
	}
	if v, ok := DecodeValue(ClassAirConditioner, 0xB3, []byte{25}); !ok || v != 25 {
		t.Fatalf("expected 25, got %v (%v)", v, ok)
	}
	if v, ok := DecodeValue(ClassAirConditioner, 0xBB, []byte{0xFF}); !ok || v != -1 {
		t.Fatalf("expected -1, got %v (%v)", v, ok)
	}
	if v, ok := DecodeValue(ClassAirConditioner, 0x80, nil); ok || v != nil {
		t.Fatalf("empty EDT must decode to (nil, false)")
	}

	b, err := EncodeValue(ClassAirConditioner, 0xB0, "Heat")
	if err != nil || !bytes.Equal(b, []byte{0x43}) {
		t.Fatalf("encode Heat failed: %x %v", b, err)
	}
	b, err = EncodeValue(ClassAirConditioner, 0xB3, "24")
	if err != nil || !bytes.Equal(b, []byte{24}) {
		t.Fatalf("encode 24 failed: %x %v", b, err)
	}
	if _, err := EncodeValue(ClassAirConditioner, 0xB3, "51"); err == nil {
		t.Fatalf("expected range error for temperature 51")
	}
}

func TestParsePropertyMapFormats(t *testing.T) {
	got, err := ParsePropertyMap([]byte{3, 0x80, 0xB0, 0xB3})
	if err != nil || !bytes.Equal(got, []byte{0x80, 0xB0, 0xB3}) {
		t.Fatalf("format 1 failed: %x %v", got, err)
	}
	bitmap := make([]byte, 17)
	bitmap[0] = 16
	bitmap[1+0] = 0x01  // 0x80
	bitmap[1+1] = 0x01  // 0x81
	bitmap[1+13] = 0x02 // 0x9D
	got, err = ParsePropertyMap(bitmap)
	if err != nil || !bytes.Equal(got, []byte{0x80, 0x81, 0x9D}) {
		t.Fatalf("format 2 failed: %x %v", got, err)
	}
	if _, err := ParsePropertyMap([]byte{}); err == nil {
		t.Fatal("expected error for empty map")
	}
	if _, err := ParsePropertyMap(bitmap[:16]); err == nil {
		t.Fatal("expected error for truncated format 2 map")
	}
}
