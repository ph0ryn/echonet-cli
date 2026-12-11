// Package transport provides the UdpTransport interface, an in-memory
// MockTransport for parallel tests without port 3610, and RealSocket with
// OS-isolated UDP 3610 coexistence and file locking.
package transport

import (
	"net/netip"
	"time"

	"github.com/ph0ryn/echonet-cli/internal/codec"
)

const EchonetPort uint16 = 3610

var MulticastAddr = netip.MustParseAddr("224.0.23.0")

// Packet is a single received or sent UDP datagram.
type Packet struct {
	Addr  netip.Addr
	Port  uint16
	Bytes []byte
}

// UDPTransport is the network abstraction consumed by internal/commands.
type UDPTransport interface {
	SendTo(dest netip.Addr, port uint16, data []byte) error
	Recv(timeout time.Duration) (*Packet, error)
	SetMulticastInterface(iface *netip.Addr) error
	IsDone() bool
	Close() error
}

// MockTransport is an in-memory UDPTransport for unit tests.
type MockTransport struct {
	queue     []Packet
	sent      []Packet
	lastIface *netip.Addr
}

func NewMock() *MockTransport {
	return &MockTransport{}
}

func (m *MockTransport) PushRecv(src netip.Addr, port uint16, data []byte) {
	cp := append([]byte(nil), data...)
	m.queue = append(m.queue, Packet{Addr: src, Port: port, Bytes: cp})
}

func (m *MockTransport) QueueFrame(src netip.Addr, f codec.Frame) {
	m.PushRecv(src, EchonetPort, f.Build())
}

func (m *MockTransport) SentPackets() []Packet {
	return m.sent
}

func (m *MockTransport) LastInterface() *netip.Addr {
	return m.lastIface
}

func (m *MockTransport) SendTo(dest netip.Addr, port uint16, data []byte) error {
	cp := append([]byte(nil), data...)
	m.sent = append(m.sent, Packet{Addr: dest, Port: port, Bytes: cp})
	return nil
}

func (m *MockTransport) Recv(_ time.Duration) (*Packet, error) {
	if len(m.queue) == 0 {
		return nil, nil
	}
	p := m.queue[0]
	m.queue = m.queue[1:]
	return &p, nil
}

func (m *MockTransport) SetMulticastInterface(iface *netip.Addr) error {
	if iface == nil {
		m.lastIface = nil
		return nil
	}
	cp := *iface
	m.lastIface = &cp
	return nil
}

func (m *MockTransport) IsDone() bool {
	return len(m.queue) == 0
}

func (m *MockTransport) Close() error {
	return nil
}
