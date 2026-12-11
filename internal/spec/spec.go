// Package spec implements the additive ECHONET Lite property dictionary.
//
// Super Class EPCs (0x80..0x9F) apply to all EOJ classes (Class == SuperClass).
// Class-specific EPCs (0xA0..0xFF) are scoped by 2-byte EOJ class so devices
// of different classes never collide. The flat declarative slice mirrors the
// shape that an MRA code generator can emit later without changing callers.
package spec

import (
	"encoding/binary"
	"fmt"
	"strconv"
	"strings"
)

// EOJClass identifies an ECHONET Lite device class (ClassGroup, ClassCode).
type EOJClass [2]byte

var (
	// SuperClass matches common EPCs (0x80..0x9F) across all EOJ classes.
	SuperClass          = EOJClass{0x00, 0x00}
	ClassNodeProfile    = EOJClass{0x0E, 0xF0}
	ClassAirConditioner = EOJClass{0x01, 0x30}
)

// ValueKind identifies how a property's EDT is decoded and encoded.
type ValueKind int

const (
	ValueRaw ValueKind = iota
	ValueEnum
	ValueU8
	ValueI8
	ValueU16Be
)

// EnumOption maps a human-readable enum name to its 1-byte ECHONET Lite code.
type EnumOption struct {
	Name string `json:"name"`
	Code byte   `json:"code"`
}

// PropSpec describes one EPC in the declarative dictionary.
type PropSpec struct {
	Class EOJClass
	EPC   byte
	Name  string
	Kind  ValueKind
	Enum  []EnumOption
	Min   *int64
	Max   *int64
}

func i64(v int64) *int64 { return &v }

var (
	operationStatusOpts = []EnumOption{
		{Name: "on", Code: 0x30},
		{Name: "off", Code: 0x31},
	}
	faultStatusOpts = []EnumOption{
		{Name: "fault", Code: 0x41},
		{Name: "no_fault", Code: 0x42},
	}
	acOperationModeOpts = []EnumOption{
		{Name: "other", Code: 0x40},
		{Name: "auto", Code: 0x41},
		{Name: "cool", Code: 0x42},
		{Name: "heat", Code: 0x43},
		{Name: "dehumidify", Code: 0x44},
		{Name: "fan", Code: 0x45},
	}
)

// Props is the declarative property dictionary (ECHONET Lite Appendix / MRA).
var Props = []PropSpec{
	// Super Class (0x80..0x9F)
	{Class: SuperClass, EPC: 0x80, Name: "operation_status", Kind: ValueEnum, Enum: operationStatusOpts},
	{Class: SuperClass, EPC: 0x81, Name: "installation_location", Kind: ValueRaw},
	{Class: SuperClass, EPC: 0x82, Name: "standard_version_info", Kind: ValueRaw},
	{Class: SuperClass, EPC: 0x83, Name: "identification_number", Kind: ValueRaw},
	{Class: SuperClass, EPC: 0x88, Name: "fault_status", Kind: ValueEnum, Enum: faultStatusOpts},
	{Class: SuperClass, EPC: 0x89, Name: "fault_description", Kind: ValueRaw},
	{Class: SuperClass, EPC: 0x8A, Name: "manufacturer_code", Kind: ValueRaw},
	{Class: SuperClass, EPC: 0x9D, Name: "status_change_announcement_property_map", Kind: ValueRaw},
	{Class: SuperClass, EPC: 0x9E, Name: "set_property_map", Kind: ValueRaw},
	{Class: SuperClass, EPC: 0x9F, Name: "get_property_map", Kind: ValueRaw},

	// Node Profile (0x0EF0)
	{Class: ClassNodeProfile, EPC: 0xD5, Name: "instance_list_notification", Kind: ValueRaw},
	{Class: ClassNodeProfile, EPC: 0xD6, Name: "self_node_instance_list_s", Kind: ValueRaw},

	// Home Air Conditioner (0x0130)
	{Class: ClassAirConditioner, EPC: 0xA0, Name: "air_flow_rate", Kind: ValueRaw},
	{Class: ClassAirConditioner, EPC: 0xB0, Name: "operation_mode", Kind: ValueEnum, Enum: acOperationModeOpts},
	{Class: ClassAirConditioner, EPC: 0xB3, Name: "temperature_setting", Kind: ValueU8, Min: i64(0), Max: i64(50)},
	{Class: ClassAirConditioner, EPC: 0xBA, Name: "room_humidity", Kind: ValueU8, Min: i64(0), Max: i64(100)},
	{Class: ClassAirConditioner, EPC: 0xBB, Name: "room_temperature", Kind: ValueI8, Min: i64(-127), Max: i64(125)},
}

// Lookup finds the PropSpec for (class, epc), checking class-specific entries
// first and falling back to SuperClass.
func Lookup(class EOJClass, epc byte) *PropSpec {
	var fallback *PropSpec
	for i := range Props {
		p := &Props[i]
		if p.EPC != epc {
			continue
		}
		if p.Class == class {
			return p
		}
		if p.Class == SuperClass {
			fallback = p
		}
	}
	return fallback
}

// DecodeValue decodes edt according to the dictionary for (class, epc).
// Returns (nil, false) for unknown EPCs, empty EDT, Raw types, or length mismatch.
func DecodeValue(class EOJClass, epc byte, edt []byte) (any, bool) {
	if len(edt) == 0 {
		return nil, false
	}
	p := Lookup(class, epc)
	if p == nil {
		return nil, false
	}
	switch p.Kind {
	case ValueEnum:
		if len(edt) != 1 {
			return nil, false
		}
		b := edt[0]
		for _, opt := range p.Enum {
			if opt.Code == b {
				return opt.Name, true
			}
		}
		return int(b), true
	case ValueU8:
		if len(edt) != 1 {
			return nil, false
		}
		return int(edt[0]), true
	case ValueI8:
		if len(edt) != 1 {
			return nil, false
		}
		return int(int8(edt[0])), true
	case ValueU16Be:
		if len(edt) != 2 {
			return nil, false
		}
		return int(binary.BigEndian.Uint16(edt)), true
	default:
		return nil, false
	}
}

// EncodeValue encodes a user-supplied string value according to the dictionary.
// Callers handle 0x-prefixed raw hex and unknown/Raw EPC fallbacks before calling this.
func EncodeValue(class EOJClass, epc byte, input string) ([]byte, error) {
	p := Lookup(class, epc)
	if p == nil {
		return nil, fmt.Errorf("unknown EPC 0x%02x for class %02x%02x: no dictionary entry", epc, class[0], class[1])
	}
	return EncodeWithSpec(p, input)
}

// EncodeWithSpec encodes input using a specific PropSpec.
func EncodeWithSpec(p *PropSpec, input string) ([]byte, error) {
	s := strings.TrimSpace(input)
	switch p.Kind {
	case ValueEnum:
		for _, opt := range p.Enum {
			if strings.EqualFold(opt.Name, s) {
				return []byte{opt.Code}, nil
			}
		}
		v, err := parseInteger(s)
		if err != nil {
			return nil, err
		}
		if v < 0 || v > 255 {
			return nil, fmt.Errorf("value %d out of range 0..=255 for EPC 0x%02x (%s)", v, p.EPC, p.Name)
		}
		return []byte{byte(v)}, nil
	case ValueU8:
		v, err := parseInteger(s)
		if err != nil {
			return nil, err
		}
		if err := checkRange(p, v, 0, 255); err != nil {
			return nil, err
		}
		return []byte{byte(v)}, nil
	case ValueI8:
		v, err := parseInteger(s)
		if err != nil {
			return nil, err
		}
		if err := checkRange(p, v, -128, 127); err != nil {
			return nil, err
		}
		return []byte{byte(int8(v))}, nil
	case ValueU16Be:
		v, err := parseInteger(s)
		if err != nil {
			return nil, err
		}
		if err := checkRange(p, v, 0, 65535); err != nil {
			return nil, err
		}
		var buf [2]byte
		binary.BigEndian.PutUint16(buf[:], uint16(v))
		return buf[:], nil
	default:
		return nil, fmt.Errorf("EPC 0x%02x (%s) is raw-typed; pass hex bytes", p.EPC, p.Name)
	}
}

func parseInteger(s string) (int64, error) {
	if strings.HasPrefix(s, "0x") || strings.HasPrefix(s, "0X") {
		v, err := strconv.ParseInt(s[2:], 16, 64)
		if err != nil {
			return 0, fmt.Errorf("invalid numeric value %q", s)
		}
		return v, nil
	}
	v, err := strconv.ParseInt(s, 10, 64)
	if err != nil {
		return 0, fmt.Errorf("invalid numeric value %q", s)
	}
	return v, nil
}

func checkRange(p *PropSpec, v, lo, hi int64) error {
	if p.Min != nil && *p.Min > lo {
		lo = *p.Min
	}
	if p.Max != nil && *p.Max < hi {
		hi = *p.Max
	}
	if v < lo || v > hi {
		return fmt.Errorf("value %d out of range %d..=%d for EPC 0x%02x (%s)", v, lo, hi, p.EPC, p.Name)
	}
	return nil
}

// ParsePropertyMap parses an ECHONET Lite property map EDT (EPCs 0x9D/0x9E/0x9F)
// in either Format 1 (count <= 15) or Format 2 (count >= 16, 16-byte bitmap).
func ParsePropertyMap(edt []byte) ([]byte, error) {
	if len(edt) == 0 {
		return nil, fmt.Errorf("empty property map")
	}
	first := edt[0]
	rest := edt[1:]
	if first <= 15 {
		count := int(first)
		if len(rest) != count {
			return nil, fmt.Errorf("property map format 1: count %d but %d EPC bytes present", count, len(rest))
		}
		out := make([]byte, count)
		copy(out, rest)
		return out, nil
	}
	if len(edt) != 17 {
		return nil, fmt.Errorf("property map format 2: expected 17 bytes, got %d", len(edt))
	}
	bitmap := edt[1:]
	var epcs []byte
	for epc := 0x80; epc <= 0xFF; epc++ {
		offset := epc - 0x80
		b := bitmap[offset%16]
		mask := byte(1 << (offset / 16))
		if b&mask != 0 {
			epcs = append(epcs, byte(epc))
		}
	}
	return epcs, nil
}
