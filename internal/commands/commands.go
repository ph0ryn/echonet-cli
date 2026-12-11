// Package commands implements all enl subcommands, depending only on
// transport.UDPTransport (never on real sockets).
package commands

import (
	"context"
	"encoding/binary"
	"fmt"
	"net/netip"
	"strconv"
	"strings"
	"time"

	"github.com/ph0ryn/echonet-cli/internal/apperr"
	"github.com/ph0ryn/echonet-cli/internal/codec"
	"github.com/ph0ryn/echonet-cli/internal/output"
	"github.com/ph0ryn/echonet-cli/internal/spec"
	"github.com/ph0ryn/echonet-cli/internal/transport"
)

const maxTimeoutMS uint64 = 86_400_000

// CommonOpts holds flags shared across subcommands.
type CommonOpts struct {
	TimeoutMS uint64
	Interface *netip.Addr
}

func (o CommonOpts) Timeout() time.Duration {
	return time.Duration(o.TimeoutMS) * time.Millisecond
}

func DefaultOpts() CommonOpts {
	return CommonOpts{TimeoutMS: 2000}
}

// Assignment is a parsed KEY=VALUE pair for `set`.
type Assignment struct {
	EPC   byte
	Value string
}

// ParseAssignment parses "EPC=VALUE".
func ParseAssignment(s string) (Assignment, error) {
	key, val, ok := strings.Cut(s, "=")
	if !ok {
		return Assignment{}, apperr.Usage(fmt.Sprintf("expected KEY=VALUE, got %q", s))
	}
	if val == "" {
		return Assignment{}, apperr.Usage(fmt.Sprintf("empty value in assignment %q", s))
	}
	epc, err := codec.ParseEPC(key)
	if err != nil {
		return Assignment{}, apperr.Usage(err.Error())
	}
	return Assignment{EPC: epc, Value: val}, nil
}

// ParseRawProp parses "EPC" or "EPC=HEX" for `raw`.
func ParseRawProp(s string) (codec.Property, error) {
	if key, val, ok := strings.Cut(s, "="); ok {
		epc, err := codec.ParseEPC(key)
		if err != nil {
			return codec.Property{}, apperr.Usage(err.Error())
		}
		edt, err := codec.ParseHex(val)
		if err != nil {
			return codec.Property{}, apperr.Usage(err.Error())
		}
		return codec.Property{EPC: epc, EDT: edt}, nil
	}
	epc, err := codec.ParseEPC(s)
	if err != nil {
		return codec.Property{}, apperr.Usage(err.Error())
	}
	return codec.Property{EPC: epc}, nil
}

// CIDRRange represents a validated IPv4 CIDR block (/20..=/32).
type CIDRRange struct {
	Network uint32
	Prefix  uint8
}

// ParseCIDR parses "a.b.c.d/prefix" and rejects prefixes broader than /20.
func ParseCIDR(s string) (CIDRRange, error) {
	trimmed := strings.TrimSpace(s)
	ipPart, prefixPart, ok := strings.Cut(trimmed, "/")
	if !ok || ipPart == "" || prefixPart == "" {
		return CIDRRange{}, apperr.Usage(fmt.Sprintf("invalid CIDR %q: expected a.b.c.d/prefix", s))
	}
	addr, err := netip.ParseAddr(ipPart)
	if err != nil || !addr.Is4() {
		return CIDRRange{}, apperr.Usage(fmt.Sprintf("invalid IPv4 address in CIDR %q", s))
	}
	p, err := strconv.Atoi(prefixPart)
	if err != nil || p < 0 || p > 32 {
		return CIDRRange{}, apperr.Usage(fmt.Sprintf("invalid CIDR prefix in %q: must be 0..=32", s))
	}
	if p < 20 {
		return CIDRRange{}, apperr.Usage(fmt.Sprintf("CIDR prefix /%d is too broad: minimum is /20", p))
	}
	ip4 := addr.As4()
	ipU32 := binary.BigEndian.Uint32(ip4[:])
	mask := uint32(0xFFFFFFFF) << (32 - uint(p))
	return CIDRRange{Network: ipU32 & mask, Prefix: uint8(p)}, nil
}

// lazyHostSweep iterates hosts in r without materializing a slice.
// Network and broadcast addresses are excluded except for /31 and /32.
func lazyHostSweep(r CIDRRange, fn func(netip.Addr) error) error {
	var broadcast uint32
	if r.Prefix == 32 {
		broadcast = r.Network
	} else {
		broadcast = r.Network | ((uint32(1) << (32 - uint(r.Prefix))) - 1)
	}
	var start, endExcl uint64
	if r.Prefix == 31 || r.Prefix == 32 {
		start = uint64(r.Network)
		endExcl = uint64(broadcast) + 1
	} else {
		start = uint64(r.Network) + 1
		endExcl = uint64(broadcast)
	}
	for cur := start; cur < endExcl; cur++ {
		var b [4]byte
		binary.BigEndian.PutUint32(b[:], uint32(cur))
		if err := fn(netip.AddrFrom4(b)); err != nil {
			return err
		}
	}
	return nil
}

type received struct {
	frame codec.Frame
	src   netip.Addr
	raw   []byte
}

func computeDeadline(opts CommonOpts) (time.Time, error) {
	if opts.TimeoutMS > maxTimeoutMS {
		return time.Time{}, apperr.Usage("timeout-ms is too large")
	}
	return time.Now().Add(opts.Timeout()), nil
}

func transact(t transport.UDPTransport, target netip.Addr, req codec.Frame, opts CommonOpts) (*received, error) {
	deadline, err := computeDeadline(opts)
	if err != nil {
		return nil, err
	}
	if err := t.SendTo(target, transport.EchonetPort, req.Build()); err != nil {
		return nil, err
	}
	for {
		remaining := time.Until(deadline)
		if remaining <= 0 {
			return nil, apperr.Timeout(fmt.Sprintf("no response from %s within %v", target, opts.Timeout()))
		}
		pkt, err := t.Recv(remaining)
		if err != nil {
			return nil, err
		}
		if pkt == nil {
			return nil, apperr.Timeout(fmt.Sprintf("no response from %s within %v", target, opts.Timeout()))
		}
		frame, err := codec.Parse(pkt.Bytes)
		if err != nil {
			continue
		}
		if pkt.Addr != target || !frame.IsStandardFormat() || !frame.HasTID || frame.TID != req.TID {
			continue
		}
		if !frame.ESV.IsResponse() && !frame.ESV.IsSNA() {
			continue
		}
		return &received{frame: frame, src: pkt.Addr, raw: pkt.Bytes}, nil
	}
}

type snaPropOutcome struct {
	EPC      string `json:"epc"`
	Accepted bool   `json:"accepted"`
	EDTHex   string `json:"edt_hex"`
}

// ensureNotSNA converts SNA responses into exit-4 DeviceRejected errors.
// Per ECHONET Lite v2.3:
//   - SetI_SNA / SetC_SNA: accepted EPCs have PDC=0; rejected EPCs echo EDT (PDC>0).
//   - Get_SNA / Inf_SNA:   accepted EPCs carry values (PDC>0); rejected EPCs have PDC=0.
func ensureNotSNA(frame codec.Frame) error {
	if !frame.ESV.IsSNA() {
		return nil
	}
	isSetSNA := frame.ESV == codec.ESVSetCSNA || frame.ESV == codec.ESVSetISNA
	props := frame.AllProperties()
	outcomes := make([]snaPropOutcome, 0, len(props))
	for _, p := range props {
		accepted := len(p.EDT) > 0
		if isSetSNA {
			accepted = len(p.EDT) == 0
		}
		outcomes = append(outcomes, snaPropOutcome{
			EPC:      codec.FormatEPC(p.EPC),
			Accepted: accepted,
			EDTHex:   codec.ToHex(p.EDT),
		})
	}
	return apperr.DeviceRejected("device rejected the request (SNA)").WithContext(outcomes)
}

func decodedProps(class spec.EOJClass, frame codec.Frame) []output.PropertyOutput {
	props := frame.AllProperties()
	out := make([]output.PropertyOutput, 0, len(props))
	for _, p := range props {
		val, ok := spec.DecodeValue(class, p.EPC, p.EDT)
		out = append(out, output.NewPropertyOutput(p.EPC, p.EDT, val, ok))
	}
	return out
}

// Get reads one or more properties from (ip, eoj) in a single UDP frame.
func Get(t transport.UDPTransport, ip netip.Addr, eoj codec.EOJ, epcs []byte, opts CommonOpts) (*output.GetOutput, error) {
	props := make([]codec.Property, len(epcs))
	for i, epc := range epcs {
		props[i] = codec.Property{EPC: epc}
	}
	if err := codec.ValidateProperties(props); err != nil {
		return nil, apperr.Usage(err.Error())
	}
	req := codec.StandardFrame(codec.GenerateTID(), codec.ControllerEOJ, eoj, codec.ESVGet, props)
	rec, err := transact(t, ip, req, opts)
	if err != nil {
		return nil, err
	}
	if err := ensureNotSNA(rec.frame); err != nil {
		return nil, err
	}
	return &output.GetOutput{
		IP:         ip.String(),
		EOJ:        codec.FormatEOJ(eoj),
		ESV:        codec.FormatESV(rec.frame.ESV),
		Properties: decodedProps(spec.EOJClass(eoj.Class()), rec.frame),
	}, nil
}

// encodeAssignmentValue follows docs/spec.md priority:
//  1. 0x/0X prefix -> always raw hex
//  2. known non-Raw EPC for EOJ class -> dictionary encoding
//  3. unknown or Raw EPC -> raw hex
func encodeAssignmentValue(class spec.EOJClass, epc byte, val string) ([]byte, error) {
	var (
		edt []byte
		err error
	)
	if strings.HasPrefix(val, "0x") || strings.HasPrefix(val, "0X") {
		edt, err = codec.ParseHex(val)
	} else if entry := spec.Lookup(class, epc); entry != nil && entry.Kind != spec.ValueRaw {
		edt, err = spec.EncodeWithSpec(entry, val)
	} else {
		edt, err = codec.ParseHex(val)
	}
	if err != nil {
		return nil, apperr.Usage(err.Error())
	}
	if len(edt) == 0 {
		return nil, apperr.Usage(fmt.Sprintf("empty value for EPC %s", codec.FormatEPC(epc)))
	}
	return edt, nil
}

// Set writes one or more properties to (ip, eoj) in a single UDP frame.
func Set(t transport.UDPTransport, ip netip.Addr, eoj codec.EOJ, assignments []Assignment, nowait bool, opts CommonOpts) (*output.SetOutput, error) {
	class := spec.EOJClass(eoj.Class())
	props := make([]codec.Property, 0, len(assignments))
	for _, a := range assignments {
		edt, err := encodeAssignmentValue(class, a.EPC, a.Value)
		if err != nil {
			return nil, err
		}
		props = append(props, codec.Property{EPC: a.EPC, EDT: edt})
	}
	if err := codec.ValidateProperties(props); err != nil {
		return nil, apperr.Usage(err.Error())
	}
	if nowait {
		req := codec.StandardFrame(codec.GenerateTID(), codec.ControllerEOJ, eoj, codec.ESVSetI, props)
		if err := t.SendTo(ip, transport.EchonetPort, req.Build()); err != nil {
			return nil, err
		}
		outProps := make([]output.PropertyOutput, 0, len(props))
		for _, p := range props {
			outProps = append(outProps, output.NewPropertyOutput(p.EPC, p.EDT, nil, false))
		}
		return &output.SetOutput{
			IP:         ip.String(),
			EOJ:        codec.FormatEOJ(eoj),
			ESV:        codec.FormatESV(codec.ESVSetI),
			Properties: outProps,
		}, nil
	}

	req := codec.StandardFrame(codec.GenerateTID(), codec.ControllerEOJ, eoj, codec.ESVSetC, props)
	rec, err := transact(t, ip, req, opts)
	if err != nil {
		return nil, err
	}
	if err := ensureNotSNA(rec.frame); err != nil {
		return nil, err
	}
	return &output.SetOutput{
		IP:         ip.String(),
		EOJ:        codec.FormatEOJ(eoj),
		ESV:        codec.FormatESV(rec.frame.ESV),
		Properties: decodedProps(class, rec.frame),
	}, nil
}

// Describe retrieves the announce (0x9D), set (0x9E), and get (0x9F) property
// maps and enriches each EPC with class-scoped dictionary metadata.
func Describe(t transport.UDPTransport, ip netip.Addr, eoj codec.EOJ, opts CommonOpts) (*output.DescribeOutput, error) {
	props := []codec.Property{{EPC: 0x9D}, {EPC: 0x9E}, {EPC: 0x9F}}
	req := codec.StandardFrame(codec.GenerateTID(), codec.ControllerEOJ, eoj, codec.ESVGet, props)
	rec, err := transact(t, ip, req, opts)
	if err != nil {
		return nil, err
	}
	if err := ensureNotSNA(rec.frame); err != nil {
		return nil, err
	}
	class := spec.EOJClass(eoj.Class())
	announce, err := propInfosFromFrame(class, rec.frame, 0x9D)
	if err != nil {
		return nil, err
	}
	settable, err := propInfosFromFrame(class, rec.frame, 0x9E)
	if err != nil {
		return nil, err
	}
	gettable, err := propInfosFromFrame(class, rec.frame, 0x9F)
	if err != nil {
		return nil, err
	}
	return &output.DescribeOutput{
		IP:       ip.String(),
		EOJ:      codec.FormatEOJ(eoj),
		Announce: announce,
		Settable: settable,
		Gettable: gettable,
	}, nil
}

func propInfosFromFrame(class spec.EOJClass, frame codec.Frame, mapEPC byte) ([]output.PropInfo, error) {
	var found *codec.Property
	for _, p := range frame.AllProperties() {
		if p.EPC == mapEPC {
			cp := p
			found = &cp
			break
		}
	}
	if found == nil {
		return []output.PropInfo{}, nil
	}
	epcs, err := spec.ParsePropertyMap(found.EDT)
	if err != nil {
		return nil, apperr.Usage(err.Error())
	}
	out := make([]output.PropInfo, 0, len(epcs))
	for _, epc := range epcs {
		if entry := spec.Lookup(class, epc); entry != nil {
			out = append(out, output.PropInfoFromSpec(entry))
		} else {
			out = append(out, output.PropInfo{EPC: codec.FormatEPC(epc)})
		}
	}
	return out, nil
}

// Raw sends an arbitrary ESV/EPC/EDT frame and returns the raw response.
// SNA responses are returned normally rather than treated as errors.
func Raw(t transport.UDPTransport, ip netip.Addr, eoj codec.EOJ, esv codec.ESV, props []codec.Property, nowait bool, opts CommonOpts) (*output.RawOutput, error) {
	if err := codec.ValidateProperties(props); err != nil {
		return nil, apperr.Usage(err.Error())
	}
	req := codec.StandardFrame(codec.GenerateTID(), codec.ControllerEOJ, eoj, esv, props)
	if nowait {
		wire := req.Build()
		if err := t.SendTo(ip, transport.EchonetPort, wire); err != nil {
			return nil, err
		}
		out := output.NewRawOutput(output.FrameOutputFromFrame(req, nil), wire)
		return &out, nil
	}
	rec, err := transact(t, ip, req, opts)
	if err != nil {
		return nil, err
	}
	out := output.NewRawOutput(output.FrameOutputFromFrame(rec.frame, &rec.src), rec.raw)
	return &out, nil
}

func parseInstanceList(edt []byte) ([]codec.EOJ, bool) {
	if len(edt) == 0 {
		return nil, false
	}
	count := int(edt[0])
	rest := edt[1:]
	if len(rest) != count*3 {
		return nil, false
	}
	instances := make([]codec.EOJ, 0, count)
	for i := 0; i < len(rest); i += 3 {
		instances = append(instances, codec.EOJ{rest[i], rest[i+1], rest[i+2]})
	}
	return instances, true
}

// Discover enumerates ECHONET Lite nodes via multicast Get(0xD6) to 224.0.23.0:3610
// plus an optional lazy CIDR sweep. Zero hits is not an error (empty nodes slice).
func Discover(t transport.UDPTransport, cidrStr string, opts CommonOpts) (*output.DiscoverOutput, error) {
	var (
		hasCIDR bool
		sweep   CIDRRange
	)
	if cidrStr != "" {
		r, err := ParseCIDR(cidrStr)
		if err != nil {
			return nil, err
		}
		sweep = r
		hasCIDR = true
	}
	if _, err := computeDeadline(opts); err != nil {
		return nil, err
	}

	tid := codec.GenerateTID()
	req := codec.StandardFrame(
		tid,
		codec.ControllerEOJ,
		codec.NodeProfileEOJ,
		codec.ESVGet,
		[]codec.Property{{EPC: 0xD6}},
	)
	wire := req.Build()

	if err := t.SendTo(transport.MulticastAddr, transport.EchonetPort, wire); err != nil {
		return nil, err
	}
	if hasCIDR {
		reached := 0
		var firstErr error
		if err := lazyHostSweep(sweep, func(host netip.Addr) error {
			// A host without a live neighbor entry fails here (macOS returns
			// EHOSTUNREACH / EHOSTDOWN for a failed ARP lookup). Sweeping a real
			// subnet always meets such hosts, so one failing host must not abort
			// the sweep and discard responses already collected. A sweep that
			// reaches nobody is still an error (broken route or socket).
			if sendErr := t.SendTo(host, transport.EchonetPort, wire); sendErr != nil {
				if firstErr == nil {
					firstErr = sendErr
				}
				return nil
			}
			reached++
			return nil
		}); err != nil {
			return nil, err
		}
		if reached == 0 && firstErr != nil {
			return nil, apperr.Network(fmt.Sprintf("CIDR sweep %s reached no host: %v", cidrStr, firstErr))
		}
	}

	deadline, err := computeDeadline(opts)
	if err != nil {
		return nil, err
	}

	nodes := make([]output.DiscoverNode, 0)
	indexByIP := make(map[string]int)

	for {
		remaining := time.Until(deadline)
		if remaining <= 0 {
			break
		}
		pkt, err := t.Recv(remaining)
		if err != nil {
			return nil, err
		}
		if pkt == nil {
			break
		}
		frame, err := codec.Parse(pkt.Bytes)
		if err != nil || !frame.IsStandardFormat() || !frame.HasTID || frame.TID != tid {
			continue
		}
		if !frame.ESV.IsResponse() && !frame.ESV.IsSNA() {
			continue
		}
		var listEDT []byte
		for _, p := range frame.AllProperties() {
			if p.EPC == 0xD6 || p.EPC == 0xD5 {
				listEDT = p.EDT
				break
			}
		}
		instances, ok := parseInstanceList(listEDT)
		if !ok {
			continue
		}
		ipStr := pkt.Addr.String()
		idx, exists := indexByIP[ipStr]
		if !exists {
			idx = len(nodes)
			indexByIP[ipStr] = idx
			nodes = append(nodes, output.DiscoverNode{
				IP:        ipStr,
				Instances: make([]string, 0, len(instances)),
			})
		}
		for _, inst := range instances {
			formatted := codec.FormatEOJ(inst)
			if !containsString(nodes[idx].Instances, formatted) {
				nodes[idx].Instances = append(nodes[idx].Instances, formatted)
			}
		}
	}
	return &output.DiscoverOutput{Nodes: nodes}, nil
}

func containsString(ss []string, target string) bool {
	for _, s := range ss {
		if s == target {
			return true
		}
	}
	return false
}

// Listen continuously receives notifications until ctx is cancelled (or mock is drained),
// replying unicast INFC_Res to any INFC frame and calling emit for each valid standard frame.
func Listen(ctx context.Context, t transport.UDPTransport, emit func(output.FrameOutput)) error {
	for {
		if ctx.Err() != nil {
			return nil
		}
		pkt, err := t.Recv(200 * time.Millisecond)
		if err != nil {
			return err
		}
		if pkt == nil {
			if t.IsDone() {
				return nil
			}
			continue
		}
		frame, err := codec.Parse(pkt.Bytes)
		if err != nil || !frame.IsStandardFormat() {
			continue
		}
		if frame.ESV == codec.ESVInfC && frame.HasTID && frame.HasHeader {
			replyProps := make([]codec.Property, 0, len(frame.Props))
			for _, p := range frame.Props {
				replyProps = append(replyProps, codec.Property{EPC: p.EPC})
			}
			reply := codec.StandardFrame(frame.TID, frame.DEOJ, frame.SEOJ, codec.ESVInfCRes, replyProps)
			if err := t.SendTo(pkt.Addr, transport.EchonetPort, reply.Build()); err != nil {
				return err
			}
		}
		emit(output.FrameOutputFromFrame(frame, &pkt.Addr))
	}
}
