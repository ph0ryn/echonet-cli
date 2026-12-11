// Package output defines every JSON structure emitted on stdout (and stderr on
// error) and generates draft 2020-12 JSON Schemas from those same structs.
package output

import (
	"encoding/json"
	"net/netip"

	"github.com/invopop/jsonschema"
	"github.com/ph0ryn/echonet-cli/internal/apperr"
	"github.com/ph0ryn/echonet-cli/internal/codec"
	"github.com/ph0ryn/echonet-cli/internal/spec"
)

const draft202012 = "https://json-schema.org/draft/2020-12/schema"

// ErrorBody is the payload inside ErrorEnvelope written to stderr on failure.
type ErrorBody struct {
	Kind    string `json:"kind"`
	Detail  string `json:"detail"`
	Context any    `json:"context,omitempty"`
}

// ErrorEnvelope is the single-line error JSON written to stderr on failure.
type ErrorEnvelope struct {
	Error ErrorBody `json:"error"`
}

// FromAppError converts an AppError into its wire ErrorEnvelope.
func FromAppError(err *apperr.AppError) ErrorEnvelope {
	return ErrorEnvelope{
		Error: ErrorBody{
			Kind:    string(err.Kind),
			Detail:  err.Detail,
			Context: err.Context,
		},
	}
}

// PropertyOutput is one property in a frame. EDTHex is always present;
// Value is omitted for empty EDT, Raw types, or unknown EPCs.
type PropertyOutput struct {
	EPC    string `json:"epc"`
	EDTHex string `json:"edt_hex"`
	Value  any    `json:"value,omitempty"`
}

// NewPropertyOutput constructs a PropertyOutput from raw bytes and an optional decoded value.
func NewPropertyOutput(epc byte, edt []byte, val any, hasVal bool) PropertyOutput {
	out := PropertyOutput{
		EPC:    codec.FormatEPC(epc),
		EDTHex: codec.ToHex(edt),
	}
	if hasVal && len(edt) > 0 {
		out.Value = val
	}
	return out
}

// FrameOutput is emitted per line by `listen` (NDJSON) and embedded in `raw`.
type FrameOutput struct {
	SrcIP      string           `json:"src_ip,omitempty"`
	EHD1       string           `json:"ehd1"`
	EHD2       string           `json:"ehd2"`
	TID        *uint16          `json:"tid,omitempty"`
	SEOJ       string           `json:"seoj,omitempty"`
	DEOJ       string           `json:"deoj,omitempty"`
	ESV        string           `json:"esv,omitempty"`
	Properties []PropertyOutput `json:"properties"`
}

// FrameOutputFromFrame converts a codec.Frame into a FrameOutput, decoding
// known properties using the source EOJ class (SEOJ for responses/notifications).
func FrameOutputFromFrame(f codec.Frame, srcIP *netip.Addr) FrameOutput {
	out := FrameOutput{
		EHD1:       codec.FormatEPC(f.EHD1),
		EHD2:       codec.FormatEPC(f.EHD2),
		Properties: make([]PropertyOutput, 0),
	}
	if srcIP != nil && srcIP.IsValid() {
		out.SrcIP = srcIP.String()
	}
	if f.HasTID {
		tid := f.TID
		out.TID = &tid
	}
	var class spec.EOJClass
	if f.HasHeader {
		out.SEOJ = codec.FormatEOJ(f.SEOJ)
		out.DEOJ = codec.FormatEOJ(f.DEOJ)
		out.ESV = codec.FormatESV(f.ESV)
		if f.ESV.IsRequest() {
			class = spec.EOJClass(f.DEOJ.Class())
		} else {
			class = spec.EOJClass(f.SEOJ.Class())
		}
	}
	for _, p := range f.AllProperties() {
		val, ok := spec.DecodeValue(class, p.EPC, p.EDT)
		out.Properties = append(out.Properties, NewPropertyOutput(p.EPC, p.EDT, val, ok))
	}
	return out
}

// RawOutput is emitted by `enl raw`.
type RawOutput struct {
	FrameOutput
	FrameHex string `json:"frame_hex"`
}

// NewRawOutput builds a RawOutput combining the decoded frame and full wire hex.
func NewRawOutput(frame FrameOutput, raw []byte) RawOutput {
	return RawOutput{
		FrameOutput: frame,
		FrameHex:    codec.ToHex(raw),
	}
}

// DiscoverNode represents one discovered ECHONET Lite node.
type DiscoverNode struct {
	IP        string   `json:"ip"`
	Instances []string `json:"instances"`
}

// DiscoverOutput is emitted by `enl discover`.
type DiscoverOutput struct {
	Nodes []DiscoverNode `json:"nodes"`
}

// GetOutput is emitted by `enl get`.
type GetOutput struct {
	IP         string           `json:"ip"`
	EOJ        string           `json:"eoj"`
	ESV        string           `json:"esv"`
	Properties []PropertyOutput `json:"properties"`
}

// SetOutput is emitted by `enl set`.
type SetOutput struct {
	IP         string           `json:"ip"`
	EOJ        string           `json:"eoj"`
	ESV        string           `json:"esv"`
	Properties []PropertyOutput `json:"properties"`
}

// RangeAllowed represents numeric min/max bounds for a PropInfo entry.
type RangeAllowed struct {
	Min int64 `json:"min"`
	Max int64 `json:"max"`
}

// PropInfo describes one EPC in `enl describe` output.
type PropInfo struct {
	EPC       string `json:"epc"`
	Name      string `json:"name,omitempty"`
	ValueType string `json:"value_type,omitempty"`
	Allowed   any    `json:"allowed,omitempty"`
}

// PropInfoFromSpec constructs a PropInfo from a dictionary PropSpec.
func PropInfoFromSpec(p *spec.PropSpec) PropInfo {
	info := PropInfo{
		EPC:  codec.FormatEPC(p.EPC),
		Name: p.Name,
	}
	switch p.Kind {
	case spec.ValueEnum:
		info.ValueType = "enum"
		info.Allowed = p.Enum
	case spec.ValueU8:
		info.ValueType = "u8"
		info.Allowed = rangeAllowed(p)
	case spec.ValueI8:
		info.ValueType = "i8"
		info.Allowed = rangeAllowed(p)
	case spec.ValueU16Be:
		info.ValueType = "u16be"
		info.Allowed = rangeAllowed(p)
	default:
		info.ValueType = "raw"
	}
	return info
}

func rangeAllowed(p *spec.PropSpec) any {
	if p.Min != nil && p.Max != nil {
		return RangeAllowed{Min: *p.Min, Max: *p.Max}
	}
	return nil
}

// DescribeOutput is emitted by `enl describe`.
type DescribeOutput struct {
	IP       string     `json:"ip"`
	EOJ      string     `json:"eoj"`
	Announce []PropInfo `json:"announce"`
	Settable []PropInfo `json:"settable"`
	Gettable []PropInfo `json:"gettable"`
}

// SchemaTargetsOutput is emitted by `enl schema` with no arguments.
type SchemaTargetsOutput struct {
	Targets []string `json:"targets"`
}

// SchemaTargets lists every valid argument to `enl schema <target>`.
var SchemaTargets = []string{
	"discover", "get", "set", "describe", "raw", "listen", "schema", "error",
}

func schemaMapFor(v any) (map[string]any, error) {
	r := &jsonschema.Reflector{
		DoNotReference: false,
	}
	s := r.Reflect(v)
	s.Version = draft202012
	b, err := json.Marshal(s)
	if err != nil {
		return nil, err
	}
	var m map[string]any
	if err := json.Unmarshal(b, &m); err != nil {
		return nil, err
	}
	m["$schema"] = draft202012
	return m, nil
}

// SchemaFor returns the draft 2020-12 JSON Schema for target, or (nil, false, nil)
// when target is unknown.
func SchemaFor(target string) (map[string]any, bool, error) {
	var sample any
	switch target {
	case "discover":
		sample = &DiscoverOutput{}
	case "get":
		sample = &GetOutput{}
	case "set":
		sample = &SetOutput{}
	case "describe":
		sample = &DescribeOutput{}
	case "raw":
		sample = &RawOutput{}
	case "listen":
		sample = &FrameOutput{}
	case "schema":
		sample = &SchemaTargetsOutput{}
	case "error":
		sample = &ErrorEnvelope{}
	default:
		return nil, false, nil
	}
	m, err := schemaMapFor(sample)
	return m, true, err
}
