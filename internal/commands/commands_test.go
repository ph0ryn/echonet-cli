package commands

import (
	"context"
	"errors"
	"net/netip"
	"testing"

	"github.com/ph0ryn/echonet-cli/internal/apperr"
	"github.com/ph0ryn/echonet-cli/internal/codec"
	"github.com/ph0ryn/echonet-cli/internal/output"
	"github.com/ph0ryn/echonet-cli/internal/transport"
)

type interceptTransport struct {
	*transport.MockTransport
	onSend func(req codec.Frame)
}

func (i *interceptTransport) SendTo(dest netip.Addr, port uint16, data []byte) error {
	if err := i.MockTransport.SendTo(dest, port, data); err != nil {
		return err
	}
	if i.onSend != nil {
		if f, err := codec.Parse(data); err == nil {
			i.onSend(f)
		}
	}
	return nil
}

func TestGetSuccessAndTIDMismatchIgnored(t *testing.T) {
	ip := netip.MustParseAddr("192.168.1.10")
	otherIP := netip.MustParseAddr("192.168.1.99")
	eoj := codec.EOJ{0x01, 0x30, 0x01}

	mock := transport.NewMock()
	tr := &interceptTransport{
		MockTransport: mock,
		onSend: func(req codec.Frame) {
			// Wrong IP
			mock.QueueFrame(otherIP, codec.StandardFrame(req.TID, eoj, codec.ControllerEOJ, codec.ESVGetRes, []codec.Property{{EPC: 0x80, EDT: []byte{0x31}}}))
			// Wrong TID
			mock.QueueFrame(ip, codec.StandardFrame(req.TID+1, eoj, codec.ControllerEOJ, codec.ESVGetRes, []codec.Property{{EPC: 0x80, EDT: []byte{0x31}}}))
			// Request frame (should be ignored)
			mock.QueueFrame(ip, codec.StandardFrame(req.TID, eoj, codec.ControllerEOJ, codec.ESVGet, []codec.Property{{EPC: 0x80}}))
			// Matching response
			mock.QueueFrame(ip, codec.StandardFrame(req.TID, eoj, codec.ControllerEOJ, codec.ESVGetRes, []codec.Property{
				{EPC: 0x80, EDT: []byte{0x30}},
				{EPC: 0xB3, EDT: []byte{25}},
			}))
		},
	}

	out, err := Get(tr, ip, eoj, []byte{0x80, 0xB3}, DefaultOpts())
	if err != nil {
		t.Fatalf("Get failed: %v", err)
	}
	if len(out.Properties) != 2 || out.Properties[0].Value != "on" || out.Properties[1].Value != 25 {
		t.Fatalf("unexpected GetOutput: %+v", out)
	}
}

func TestGetTimeout(t *testing.T) {
	mock := transport.NewMock()
	_, err := Get(mock, netip.MustParseAddr("192.168.1.10"), codec.EOJ{0x01, 0x30, 0x01}, []byte{0x80}, DefaultOpts())
	var appErr *apperr.AppError
	if !errors.As(err, &appErr) || appErr.ExitCode() != 3 {
		t.Fatalf("expected timeout (exit 3), got %v", err)
	}
}

func TestSNAAcceptedSemanticsGetVsSet(t *testing.T) {
	ip := netip.MustParseAddr("192.168.1.10")
	eoj := codec.EOJ{0x01, 0x30, 0x01}

	// Get_SNA: non-empty EDT = accepted, empty EDT = rejected.
	mockGet := transport.NewMock()
	trGet := &interceptTransport{
		MockTransport: mockGet,
		onSend: func(req codec.Frame) {
			mockGet.QueueFrame(ip, codec.StandardFrame(req.TID, eoj, codec.ControllerEOJ, codec.ESVGetSNA, []codec.Property{
				{EPC: 0x80, EDT: []byte{0x30}}, // accepted
				{EPC: 0xFF, EDT: nil},          // rejected
			}))
		},
	}
	_, err := Get(trGet, ip, eoj, []byte{0x80, 0xFF}, DefaultOpts())
	var appErr *apperr.AppError
	if !errors.As(err, &appErr) || appErr.ExitCode() != 4 {
		t.Fatalf("expected Get SNA (exit 4), got %v", err)
	}
	outcomes := appErr.Context.([]snaPropOutcome)
	if !outcomes[0].Accepted || outcomes[1].Accepted {
		t.Fatalf("Get_SNA accepted flags wrong: %+v", outcomes)
	}

	// SetC_SNA: empty EDT = accepted, non-empty EDT = rejected.
	mockSet := transport.NewMock()
	trSet := &interceptTransport{
		MockTransport: mockSet,
		onSend: func(req codec.Frame) {
			mockSet.QueueFrame(ip, codec.StandardFrame(req.TID, eoj, codec.ControllerEOJ, codec.ESVSetCSNA, []codec.Property{
				{EPC: 0x80, EDT: nil},          // accepted
				{EPC: 0xB3, EDT: []byte{0x19}}, // rejected (echoed EDT)
			}))
		},
	}
	_, err = Set(trSet, ip, eoj, []Assignment{{EPC: 0x80, Value: "on"}, {EPC: 0xB3, Value: "25"}}, false, DefaultOpts())
	if !errors.As(err, &appErr) || appErr.ExitCode() != 4 {
		t.Fatalf("expected SetC SNA (exit 4), got %v", err)
	}
	outcomes = appErr.Context.([]snaPropOutcome)
	if !outcomes[0].Accepted || outcomes[1].Accepted {
		t.Fatalf("SetC_SNA accepted flags wrong: %+v", outcomes)
	}
}

func TestSetValuePriorityAndNowait(t *testing.T) {
	ip := netip.MustParseAddr("192.168.1.10")
	eoj := codec.EOJ{0x01, 0x30, 0x01}
	mock := transport.NewMock()

	// 1. 0x prefix overrides dictionary (0x25 = 37, not decimal 25)
	// 2. known EPC uses dictionary ("cool" -> 0x42, "25" -> 0x19)
	// 3. unknown EPC uses raw hex ("dead")
	out, err := Set(mock, ip, eoj, []Assignment{
		{EPC: 0xB0, Value: "cool"},
		{EPC: 0xB3, Value: "0x25"},
		{EPC: 0xF0, Value: "dead"},
	}, true, DefaultOpts())
	if err != nil {
		t.Fatalf("Set nowait failed: %v", err)
	}
	if out.ESV != "60" || len(mock.SentPackets()) != 1 {
		t.Fatalf("unexpected SetOutput or sent count: %+v", out)
	}
	sent, err := codec.Parse(mock.SentPackets()[0].Bytes)
	if err != nil {
		t.Fatalf("parse sent frame failed: %v", err)
	}
	if sent.Props[0].EDT[0] != 0x42 || sent.Props[1].EDT[0] != 0x25 || codec.ToHex(sent.Props[2].EDT) != "dead" {
		t.Fatalf("unexpected encoded EDTs: %+v", sent.Props)
	}
}

func TestDiscoverZeroHitsAndCIDRGuard(t *testing.T) {
	mock := transport.NewMock()
	// /19 rejected before sending anything
	_, err := Discover(mock, "192.168.0.0/19", DefaultOpts())
	var appErr *apperr.AppError
	if !errors.As(err, &appErr) || appErr.ExitCode() != 1 || len(mock.SentPackets()) != 0 {
		t.Fatalf("expected /19 usage error with 0 packets sent, got %v (sent=%d)", err, len(mock.SentPackets()))
	}

	// Zero hits -> exit 0 + empty slice (uses Get + 0xD6)
	out, err := Discover(mock, "192.168.1.0/30", DefaultOpts())
	if err != nil {
		t.Fatalf("Discover zero hits must succeed, got %v", err)
	}
	if len(out.Nodes) != 0 {
		t.Fatalf("expected 0 nodes, got %+v", out.Nodes)
	}
	// 1 multicast + 2 hosts (.1, .2) for /30
	if len(mock.SentPackets()) != 3 {
		t.Fatalf("expected 3 sent packets, got %d", len(mock.SentPackets()))
	}
	f, _ := codec.Parse(mock.SentPackets()[0].Bytes)
	if f.ESV != codec.ESVGet || len(f.Props) != 1 || f.Props[0].EPC != 0xD6 {
		t.Fatalf("discover must send Get(0xD6), got ESV=%x props=%+v", f.ESV, f.Props)
	}
}

// sweepTransport simulates per-host send failures during a CIDR sweep.
// macOS answers sendto with EHOSTUNREACH / EHOSTDOWN when the neighbor entry
// for a host is in the failed state, which happens for hosts that do not exist.
type sweepTransport struct {
	*transport.MockTransport
	sendErr func(dest netip.Addr) error
	respond func(req codec.Frame, dest netip.Addr)
}

func (s *sweepTransport) SendTo(dest netip.Addr, port uint16, data []byte) error {
	if s.sendErr != nil {
		if err := s.sendErr(dest); err != nil {
			return err
		}
	}
	if err := s.MockTransport.SendTo(dest, port, data); err != nil {
		return err
	}
	if s.respond != nil {
		if f, err := codec.Parse(data); err == nil {
			s.respond(f, dest)
		}
	}
	return nil
}

func TestDiscoverCIDRSweepToleratesUnreachableHosts(t *testing.T) {
	devIP := netip.MustParseAddr("192.168.1.2")
	mock := transport.NewMock()
	tr := &sweepTransport{
		MockTransport: mock,
		sendErr: func(dest netip.Addr) error {
			if dest == transport.MulticastAddr || dest == devIP {
				return nil
			}
			return errors.New("write udp4: sendto: no route to host")
		},
		respond: func(req codec.Frame, dest netip.Addr) {
			if dest != devIP {
				return
			}
			mock.QueueFrame(devIP, codec.StandardFrame(req.TID, codec.NodeProfileEOJ, codec.ControllerEOJ, codec.ESVGetRes, []codec.Property{
				{EPC: 0xD6, EDT: []byte{0x01, 0x01, 0x30, 0x01}},
			}))
		},
	}

	out, err := Discover(tr, "192.168.1.0/29", DefaultOpts())
	if err != nil {
		t.Fatalf("Discover must skip unreachable sweep hosts, got %v", err)
	}
	if len(out.Nodes) != 1 || out.Nodes[0].IP != "192.168.1.2" || len(out.Nodes[0].Instances) != 1 || out.Nodes[0].Instances[0] != "013001" {
		t.Fatalf("unexpected DiscoverOutput: %+v", out)
	}
}

func TestDiscoverCIDRSweepFailsWhenNoHostReachable(t *testing.T) {
	mock := transport.NewMock()
	tr := &sweepTransport{
		MockTransport: mock,
		sendErr: func(dest netip.Addr) error {
			if dest == transport.MulticastAddr {
				return nil
			}
			return errors.New("write udp4: sendto: no route to host")
		},
	}

	_, err := Discover(tr, "192.168.1.0/30", DefaultOpts())
	var appErr *apperr.AppError
	if !errors.As(err, &appErr) || appErr.ExitCode() != 5 {
		t.Fatalf("expected network error (exit 5) when no sweep host is reachable, got %v", err)
	}
}

func TestDescribeWithMetadata(t *testing.T) {
	ip := netip.MustParseAddr("192.168.1.10")
	eoj := codec.EOJ{0x01, 0x30, 0x01}
	mock := transport.NewMock()
	tr := &interceptTransport{
		MockTransport: mock,
		onSend: func(req codec.Frame) {
			mock.QueueFrame(ip, codec.StandardFrame(req.TID, eoj, codec.ControllerEOJ, codec.ESVGetRes, []codec.Property{
				{EPC: 0x9D, EDT: []byte{1, 0x80}},
				{EPC: 0x9E, EDT: []byte{2, 0x80, 0xB3}},
				{EPC: 0x9F, EDT: []byte{1, 0xBB}},
			}))
		},
	}
	out, err := Describe(tr, ip, eoj, DefaultOpts())
	if err != nil {
		t.Fatalf("Describe failed: %v", err)
	}
	if len(out.Settable) != 2 || out.Settable[1].Name != "temperature_setting" || out.Gettable[0].Name != "room_temperature" {
		t.Fatalf("unexpected DescribeOutput: %+v", out)
	}
}

func TestListenRepliesINFCRes(t *testing.T) {
	ip := netip.MustParseAddr("192.168.1.10")
	eoj := codec.EOJ{0x01, 0x30, 0x01}
	mock := transport.NewMock()
	mock.QueueFrame(ip, codec.StandardFrame(0x5555, eoj, codec.ControllerEOJ, codec.ESVInfC, []codec.Property{
		{EPC: 0x80, EDT: []byte{0x30}},
	}))

	var emitted []output.FrameOutput
	if err := Listen(context.Background(), mock, func(f output.FrameOutput) {
		emitted = append(emitted, f)
	}); err != nil {
		t.Fatalf("Listen failed: %v", err)
	}
	if len(emitted) != 1 || emitted[0].ESV != "74" {
		t.Fatalf("unexpected emitted frames: %+v", emitted)
	}
	if len(mock.SentPackets()) != 1 || mock.SentPackets()[0].Addr != ip {
		t.Fatalf("expected 1 unicast INFC_Res reply, got %+v", mock.SentPackets())
	}
	reply, err := codec.Parse(mock.SentPackets()[0].Bytes)
	if err != nil || reply.ESV != codec.ESVInfCRes || reply.TID != 0x5555 || len(reply.Props[0].EDT) != 0 {
		t.Fatalf("invalid INFC_Res reply: %+v %v", reply, err)
	}
}
