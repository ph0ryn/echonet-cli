// Package codec implements the zero-dependency, lossless ECHONET Lite frame
// parser and builder (ECHONET Lite Specification Version 2.3, Appendix 1).
//
// Unknown EHD2, ESV, EOJ, and EPC values are preserved without error and EDT
// bytes are kept raw. Value decoding, name resolution, and range validation
// belong in internal/spec, never here.
package codec

import (
	"encoding/binary"
	"encoding/hex"
	"errors"
	"fmt"
	"os"
	"strings"
	"sync/atomic"
	"time"
)

// EOJ is an ECHONET Lite Object identifier: [ClassGroup, ClassCode, InstanceCode].
type EOJ [3]byte

// Class returns the 2-byte class identifier (ClassGroup, ClassCode).
func (e EOJ) Class() [2]byte {
	return [2]byte{e[0], e[1]}
}

const (
	EHD1          byte = 0x10
	EHD2Standard  byte = 0x81
	EHD2Arbitrary byte = 0x82
)

var (
	ControllerEOJ  = EOJ{0x05, 0xFF, 0x01}
	NodeProfileEOJ = EOJ{0x0E, 0xF0, 0x01}
)

// Property is a single EPC + EDT entry in a standard or SetGet frame.
type Property struct {
	EPC byte
	EDT []byte
}

// ESV is an ECHONET Lite Service code.
type ESV byte

const (
	ESVSetI      ESV = 0x60
	ESVSetC      ESV = 0x61
	ESVGet       ESV = 0x62
	ESVInfReq    ESV = 0x63
	ESVSetGet    ESV = 0x6E
	ESVSetRes    ESV = 0x71
	ESVGetRes    ESV = 0x72
	ESVInf       ESV = 0x73
	ESVInfC      ESV = 0x74
	ESVInfCRes   ESV = 0x7A
	ESVSetGetRes ESV = 0x7E
	ESVSetISNA   ESV = 0x50
	ESVSetCSNA   ESV = 0x51
	ESVGetSNA    ESV = 0x52
	ESVInfSNA    ESV = 0x53
	ESVSetGetSNA ESV = 0x5E
)

// Name returns the canonical service name, or "" for unknown ESV values.
func (e ESV) Name() string {
	switch e {
	case ESVSetI:
		return "SetI"
	case ESVSetC:
		return "SetC"
	case ESVGet:
		return "Get"
	case ESVInfReq:
		return "InfReq"
	case ESVSetGet:
		return "SetGet"
	case ESVSetRes:
		return "SetRes"
	case ESVGetRes:
		return "GetRes"
	case ESVInf:
		return "Inf"
	case ESVInfC:
		return "InfC"
	case ESVInfCRes:
		return "InfCRes"
	case ESVSetGetRes:
		return "SetGetRes"
	case ESVSetISNA:
		return "SetISna"
	case ESVSetCSNA:
		return "SetCSna"
	case ESVGetSNA:
		return "GetSna"
	case ESVInfSNA:
		return "InfSna"
	case ESVSetGetSNA:
		return "SetGetSna"
	default:
		return ""
	}
}

// IsResponse reports whether e is a response service code.
// INFC (0x74) is a request-like notification and is excluded.
func (e ESV) IsResponse() bool {
	switch e {
	case ESVSetRes, ESVGetRes, ESVInf, ESVInfCRes, ESVSetGetRes:
		return true
	default:
		return false
	}
}

// IsSNA reports whether e is a Service Not Available (rejection) code.
func (e ESV) IsSNA() bool {
	switch e {
	case ESVSetISNA, ESVSetCSNA, ESVGetSNA, ESVInfSNA, ESVSetGetSNA:
		return true
	default:
		return false
	}
}

// IsRequest reports whether e is a request service code.
func (e ESV) IsRequest() bool {
	switch e {
	case ESVSetI, ESVSetC, ESVGet, ESVInfReq, ESVSetGet:
		return true
	default:
		return false
	}
}

// IsSetGet reports whether e uses the two-section OPCSet/OPCGet layout.
func (e ESV) IsSetGet() bool {
	return e == ESVSetGet || e == ESVSetGetRes || e == ESVSetGetSNA
}

// EdataKind identifies the wire structure carried in Frame.
type EdataKind int

const (
	EdataStandard EdataKind = iota
	EdataSetGet
	EdataArbitrary
	EdataUnknown
)

// Frame is a lossless representation of an ECHONET Lite UDP datagram.
type Frame struct {
	EHD1 byte
	EHD2 byte
	Kind EdataKind

	// Present for Standard, SetGet, Arbitrary.
	HasTID bool
	TID    uint16

	// Present for Standard and SetGet.
	HasHeader bool
	SEOJ      EOJ
	DEOJ      EOJ
	ESV       ESV

	// Standard properties.
	Props []Property

	// SetGet properties.
	SetProps []Property
	GetProps []Property

	// Arbitrary (bytes after TID) or Unknown (bytes after EHD2).
	Payload []byte
}

// StandardFrame constructs a standard format (EHD2=0x81) frame.
func StandardFrame(tid uint16, seoj, deoj EOJ, esv ESV, props []Property) Frame {
	return Frame{
		EHD1:      EHD1,
		EHD2:      EHD2Standard,
		Kind:      EdataStandard,
		HasTID:    true,
		TID:       tid,
		HasHeader: true,
		SEOJ:      seoj,
		DEOJ:      deoj,
		ESV:       esv,
		Props:     props,
	}
}

// SetGetFrame constructs a SetGet (0x6E / 0x7E / 0x5E) standard format frame.
func SetGetFrame(tid uint16, seoj, deoj EOJ, esv ESV, setProps, getProps []Property) Frame {
	return Frame{
		EHD1:      EHD1,
		EHD2:      EHD2Standard,
		Kind:      EdataSetGet,
		HasTID:    true,
		TID:       tid,
		HasHeader: true,
		SEOJ:      seoj,
		DEOJ:      deoj,
		ESV:       esv,
		SetProps:  setProps,
		GetProps:  getProps,
	}
}

// IsStandardFormat reports whether the frame uses EHD1=0x10 and EHD2=0x81.
func (f Frame) IsStandardFormat() bool {
	return f.EHD1 == EHD1 && f.EHD2 == EHD2Standard && (f.Kind == EdataStandard || f.Kind == EdataSetGet)
}

// AllProperties returns the properties slice (SetProps followed by GetProps for SetGet).
func (f Frame) AllProperties() []Property {
	switch f.Kind {
	case EdataStandard:
		return f.Props
	case EdataSetGet:
		out := make([]Property, 0, len(f.SetProps)+len(f.GetProps))
		out = append(out, f.SetProps...)
		out = append(out, f.GetProps...)
		return out
	default:
		return nil
	}
}

// Parse decodes raw bytes into a lossless Frame.
func Parse(data []byte) (Frame, error) {
	if len(data) < 2 {
		return Frame{}, fmt.Errorf("frame too short: %d byte(s), need at least 2", len(data))
	}
	ehd1, ehd2 := data[0], data[1]
	if ehd1 != EHD1 {
		return Frame{}, fmt.Errorf("invalid EHD1: 0x%02X (expected 0x%02X)", ehd1, EHD1)
	}
	switch ehd2 {
	case EHD2Standard:
		return parseStandard(data, ehd1, ehd2)
	case EHD2Arbitrary:
		if len(data) < 4 {
			return Frame{}, fmt.Errorf("arbitrary frame too short: %d byte(s), need at least 4", len(data))
		}
		tid := binary.BigEndian.Uint16(data[2:4])
		payload := append([]byte(nil), data[4:]...)
		return Frame{
			EHD1:    ehd1,
			EHD2:    ehd2,
			Kind:    EdataArbitrary,
			HasTID:  true,
			TID:     tid,
			Payload: payload,
		}, nil
	default:
		payload := append([]byte(nil), data[2:]...)
		return Frame{
			EHD1:    ehd1,
			EHD2:    ehd2,
			Kind:    EdataUnknown,
			Payload: payload,
		}, nil
	}
}

func parseStandard(data []byte, ehd1, ehd2 byte) (Frame, error) {
	// EHD(2) + TID(2) + SEOJ(3) + DEOJ(3) + ESV(1) + OPC(1) = 12
	if len(data) < 12 {
		return Frame{}, fmt.Errorf("standard frame too short: %d byte(s), need at least 12", len(data))
	}
	tid := binary.BigEndian.Uint16(data[2:4])
	seoj := EOJ{data[4], data[5], data[6]}
	deoj := EOJ{data[7], data[8], data[9]}
	esv := ESV(data[10])

	offset := 11
	if esv.IsSetGet() {
		setProps, next, err := parseProperties(data, offset)
		if err != nil {
			return Frame{}, fmt.Errorf("set section: %w", err)
		}
		getProps, end, err := parseProperties(data, next)
		if err != nil {
			return Frame{}, fmt.Errorf("get section: %w", err)
		}
		if end != len(data) {
			return Frame{}, fmt.Errorf("trailing bytes in SetGet frame: %d extra byte(s)", len(data)-end)
		}
		return Frame{
			EHD1:      ehd1,
			EHD2:      ehd2,
			Kind:      EdataSetGet,
			HasTID:    true,
			TID:       tid,
			HasHeader: true,
			SEOJ:      seoj,
			DEOJ:      deoj,
			ESV:       esv,
			SetProps:  setProps,
			GetProps:  getProps,
		}, nil
	}

	props, end, err := parseProperties(data, offset)
	if err != nil {
		return Frame{}, err
	}
	if end != len(data) {
		return Frame{}, fmt.Errorf("trailing bytes in standard frame: %d extra byte(s)", len(data)-end)
	}
	return Frame{
		EHD1:      ehd1,
		EHD2:      ehd2,
		Kind:      EdataStandard,
		HasTID:    true,
		TID:       tid,
		HasHeader: true,
		SEOJ:      seoj,
		DEOJ:      deoj,
		ESV:       esv,
		Props:     props,
	}, nil
}

func parseProperties(data []byte, offset int) ([]Property, int, error) {
	if offset >= len(data) {
		return nil, 0, fmt.Errorf("truncated frame: missing OPC at offset %d", offset)
	}
	opc := int(data[offset])
	offset++
	props := make([]Property, 0, opc)
	for i := 0; i < opc; i++ {
		if offset+2 > len(data) {
			return nil, 0, fmt.Errorf("truncated property %d: missing EPC/PDC at offset %d", i, offset)
		}
		epc := data[offset]
		pdc := int(data[offset+1])
		offset += 2
		if offset+pdc > len(data) {
			return nil, 0, fmt.Errorf("truncated property %d (EPC 0x%02X): PDC=%d exceeds remaining %d byte(s)", i, epc, pdc, len(data)-offset)
		}
		edt := append([]byte(nil), data[offset:offset+pdc]...)
		offset += pdc
		props = append(props, Property{EPC: epc, EDT: edt})
	}
	return props, offset, nil
}

// Build serializes the Frame into wire bytes.
func (f Frame) Build() []byte {
	switch f.Kind {
	case EdataStandard:
		out := make([]byte, 0, 12+len(f.Props)*3)
		out = append(out, f.EHD1, f.EHD2)
		out = binary.BigEndian.AppendUint16(out, f.TID)
		out = append(out, f.SEOJ[0], f.SEOJ[1], f.SEOJ[2])
		out = append(out, f.DEOJ[0], f.DEOJ[1], f.DEOJ[2])
		out = append(out, byte(f.ESV))
		out = appendProperties(out, f.Props)
		return out
	case EdataSetGet:
		out := make([]byte, 0, 13+(len(f.SetProps)+len(f.GetProps))*3)
		out = append(out, f.EHD1, f.EHD2)
		out = binary.BigEndian.AppendUint16(out, f.TID)
		out = append(out, f.SEOJ[0], f.SEOJ[1], f.SEOJ[2])
		out = append(out, f.DEOJ[0], f.DEOJ[1], f.DEOJ[2])
		out = append(out, byte(f.ESV))
		out = appendProperties(out, f.SetProps)
		out = appendProperties(out, f.GetProps)
		return out
	case EdataArbitrary:
		out := make([]byte, 0, 4+len(f.Payload))
		out = append(out, f.EHD1, f.EHD2)
		out = binary.BigEndian.AppendUint16(out, f.TID)
		out = append(out, f.Payload...)
		return out
	default:
		out := make([]byte, 0, 2+len(f.Payload))
		out = append(out, f.EHD1, f.EHD2)
		out = append(out, f.Payload...)
		return out
	}
}

func appendProperties(dst []byte, props []Property) []byte {
	dst = append(dst, byte(len(props)))
	for _, p := range props {
		dst = append(dst, p.EPC, byte(len(p.EDT)))
		dst = append(dst, p.EDT...)
	}
	return dst
}

// ValidateProperties rejects property slices that exceed the 1-byte OPC/PDC wire limits.
func ValidateProperties(props []Property) error {
	if len(props) > 255 {
		return fmt.Errorf("too many properties: %d (max 255)", len(props))
	}
	for _, p := range props {
		if len(p.EDT) > 255 {
			return fmt.Errorf("EDT for EPC %s is too long: %d bytes (max 255)", FormatEPC(p.EPC), len(p.EDT))
		}
	}
	return nil
}

var tidCounter atomic.Uint32

// GenerateTID creates a transaction ID mixing current time, PID, and a
// per-process counter to avoid collisions across controllers and rapid calls.
func GenerateTID() uint16 {
	now := uint64(time.Now().UnixNano())
	pid := uint64(os.Getpid())
	seq := uint64(tidCounter.Add(1))
	mixed := (now ^ (now >> 16) ^ (pid * 0x9E37) ^ (seq * 0x517C)) & 0xFFFF
	return uint16(mixed)
}

// ParseEOJ parses a 6-hex-digit EOJ string (optional 0x/0X prefix, case-insensitive).
func ParseEOJ(s string) (EOJ, error) {
	b, err := ParseHex(s)
	if err != nil {
		return EOJ{}, fmt.Errorf("invalid EOJ %q: %w", s, err)
	}
	if len(b) != 3 {
		return EOJ{}, fmt.Errorf("invalid EOJ %q: expected 6 hex digits (3 bytes), got %d byte(s)", s, len(b))
	}
	return EOJ{b[0], b[1], b[2]}, nil
}

// ParseEPC parses a 2-hex-digit EPC string (optional 0x/0X prefix, case-insensitive).
func ParseEPC(s string) (byte, error) {
	b, err := ParseHex(s)
	if err != nil {
		return 0, fmt.Errorf("invalid EPC %q: %w", s, err)
	}
	if len(b) != 1 {
		return 0, fmt.Errorf("invalid EPC %q: expected 2 hex digits (1 byte), got %d byte(s)", s, len(b))
	}
	return b[0], nil
}

// ParseESV parses a 2-hex-digit ESV or a canonical service name (case-insensitive).
func ParseESV(s string) (ESV, error) {
	trimmed := strings.TrimSpace(s)
	if trimmed == "" {
		return 0, errors.New("empty ESV")
	}
	switch strings.ToLower(trimmed) {
	case "seti":
		return ESVSetI, nil
	case "setc":
		return ESVSetC, nil
	case "get":
		return ESVGet, nil
	case "infreq", "inf_req":
		return ESVInfReq, nil
	case "setget":
		return ESVSetGet, nil
	case "setres", "set_res":
		return ESVSetRes, nil
	case "getres", "get_res":
		return ESVGetRes, nil
	case "inf":
		return ESVInf, nil
	case "infc":
		return ESVInfC, nil
	case "infcres", "infc_res":
		return ESVInfCRes, nil
	case "setgetres", "setget_res":
		return ESVSetGetRes, nil
	case "setisna", "seti_sna":
		return ESVSetISNA, nil
	case "setcsna", "setc_sna":
		return ESVSetCSNA, nil
	case "getsna", "get_sna":
		return ESVGetSNA, nil
	case "infsna", "inf_sna":
		return ESVInfSNA, nil
	case "setgetsna", "setget_sna":
		return ESVSetGetSNA, nil
	}
	b, err := ParseHex(trimmed)
	if err != nil || len(b) != 1 {
		return 0, fmt.Errorf("invalid ESV %q: expected 2 hex digits or known service name", s)
	}
	return ESV(b[0]), nil
}

// ParseHex parses an even-length hexadecimal string with optional 0x/0X prefix.
func ParseHex(s string) ([]byte, error) {
	trimmed := strings.TrimSpace(s)
	trimmed = strings.TrimPrefix(trimmed, "0x")
	trimmed = strings.TrimPrefix(trimmed, "0X")
	if len(trimmed)%2 != 0 {
		return nil, fmt.Errorf("odd-length hex string %q", s)
	}
	if len(trimmed) == 0 {
		return []byte{}, nil
	}
	b, err := hex.DecodeString(trimmed)
	if err != nil {
		return nil, fmt.Errorf("invalid hex %q: %w", s, err)
	}
	return b, nil
}

// FormatEOJ formats an EOJ as 6 lowercase hex digits.
func FormatEOJ(e EOJ) string {
	return fmt.Sprintf("%02x%02x%02x", e[0], e[1], e[2])
}

// FormatEPC formats a byte as 2 lowercase hex digits.
func FormatEPC(b byte) string {
	return fmt.Sprintf("%02x", b)
}

// FormatESV formats an ESV as 2 lowercase hex digits.
func FormatESV(e ESV) string {
	return fmt.Sprintf("%02x", byte(e))
}

// ToHex encodes bytes as lowercase hexadecimal.
func ToHex(b []byte) string {
	return hex.EncodeToString(b)
}
