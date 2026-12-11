package transport

import (
	"context"
	"errors"
	"fmt"
	"net"
	"net/netip"
	"os"
	"path/filepath"
	"runtime"
	"syscall"
	"time"

	"github.com/ph0ryn/echonet-cli/internal/apperr"
	"golang.org/x/net/ipv4"
)

const (
	recvBufSize       = 4096
	lockRetryInterval = 10 * time.Millisecond
)

// RealSocket wraps a real IPv4 UDP socket and optional serialization file lock.
// Close always closes the socket BEFORE releasing lockFile (docs/architecture.md).
type RealSocket struct {
	conn       *net.UDPConn
	pconn      *ipv4.PacketConn
	lockFile   *os.File
	mcastIface *netip.Addr
}

// LockPath returns the lock file path for one-shot serialization.
// ENL_LOCK_PATH overrides the default. On Unix it is fixed to /tmp/enl.lock
// (deliberately ignoring TMPDIR so cron and interactive shells share one lock).
func LockPath() string {
	if p := os.Getenv("ENL_LOCK_PATH"); p != "" {
		return p
	}
	if runtime.GOOS == "windows" {
		return filepath.Join(os.TempDir(), "enl.lock")
	}
	return "/tmp/enl.lock"
}

// NewOneShot opens the UDP 3610 socket serialized across processes via an
// exclusive file lock. When bindIP is non-nil the socket binds that
// specific local IPv4 address instead of 0.0.0.0: binding the routed
// source address for the destination keeps unicast responses in this
// socket even while a `listen` process holds 224.0.23.0:3610, because an
// exact address match wins over the multicast-bound socket.
func NewOneShot(lockTimeout time.Duration, bindIP *netip.Addr) (*RealSocket, error) {
	lockFile, err := acquireLock(LockPath(), lockTimeout)
	if err != nil {
		return nil, err
	}
	bindAddr := fmt.Sprintf("0.0.0.0:%d", EchonetPort)
	if bindIP != nil && bindIP.IsValid() {
		bindAddr = net.JoinHostPort(bindIP.String(), fmt.Sprint(EchonetPort))
	}
	conn, err := listenUDP(bindAddr, true, true)
	if err != nil {
		_ = releaseLock(lockFile)
		return nil, apperr.Network(fmt.Sprintf("bind %s failed: %v", bindAddr, err))
	}
	return &RealSocket{
		conn:     conn,
		pconn:    ipv4.NewPacketConn(conn),
		lockFile: lockFile,
	}, nil
}

// NewEphemeral opens 0.0.0.0:0 with no file lock (used for --nowait).
func NewEphemeral() (*RealSocket, error) {
	conn, err := listenUDP("0.0.0.0:0", false, false)
	if err != nil {
		return nil, apperr.Network(fmt.Sprintf("bind ephemeral socket failed: %v", err))
	}
	return &RealSocket{
		conn:  conn,
		pconn: ipv4.NewPacketConn(conn),
	}, nil
}

// NewListener opens the multicast notification listener on port 3610.
// On non-Windows it binds 224.0.23.0:3610; on Windows it binds 0.0.0.0:3610
// and joins the multicast group.
//
// The listener socket deliberately does NOT set SO_REUSEPORT (macOS):
// with REUSEPORT on both sockets the kernel hash-distributes unicast
// responses between the one-shot socket and this socket, so a
// concurrent one-shot command times out even though the device replied.
// One-shot sockets instead bind the routed source address for their
// destination (see NewOneShot), whose exact address match wins unicast
// delivery, while multicast packets still reach this socket.
func NewListener(ifaceAddr *netip.Addr) (*RealSocket, error) {
	bindAddr := listenerBindAddr()
	conn, err := listenUDP(bindAddr, true, false)
	if err != nil {
		return nil, apperr.Network(fmt.Sprintf("bind %s failed: %v", bindAddr, err))
	}
	pconn := ipv4.NewPacketConn(conn)
	var ifi *net.Interface
	if ifaceAddr != nil && ifaceAddr.IsValid() {
		ifi, err = interfaceByIP(*ifaceAddr)
		if err != nil {
			_ = conn.Close()
			return nil, apperr.Network(fmt.Sprintf("multicast interface %s: %v", ifaceAddr, err))
		}
	}
	group := &net.UDPAddr{IP: MulticastAddr.AsSlice(), Port: int(EchonetPort)}
	joinErr := pconn.JoinGroup(ifi, group)
	if joinErr != nil && ifi == nil {
		// JoinGroup(nil) fails with EADDRNOTAVAIL on multihomed hosts
		// (e.g. macOS machines with VPN/tunnel interfaces) because the
		// kernel cannot pick a multicast interface for a wildcard join.
		// Retry with the interface the kernel routes multicast traffic
		// through, derived from the source address it selects for the
		// multicast destination.
		if src, srcErr := RoutedSourceIPv4(MulticastAddr); srcErr == nil {
			if routedIfi, rErr := interfaceByIP(src); rErr == nil {
				joinErr = pconn.JoinGroup(routedIfi, group)
			}
		}
	}
	if joinErr != nil {
		_ = conn.Close()
		return nil, apperr.Network(fmt.Sprintf("join multicast %s failed: %v", MulticastAddr, joinErr))
	}
	return &RealSocket{
		conn:       conn,
		pconn:      pconn,
		mcastIface: ifaceAddr,
	}, nil
}

func listenUDP(addr string, reuse, reusePort bool) (*net.UDPConn, error) {
	lc := net.ListenConfig{}
	if reuse {
		lc.Control = socketControl(reusePort)
	}
	pc, err := lc.ListenPacket(context.Background(), "udp4", addr)
	if err != nil {
		return nil, err
	}
	udpConn, ok := pc.(*net.UDPConn)
	if !ok {
		_ = pc.Close()
		return nil, fmt.Errorf("unexpected packet conn type %T", pc)
	}
	return udpConn, nil
}

func (s *RealSocket) SetMulticastInterface(iface *netip.Addr) error {
	if iface == nil {
		s.mcastIface = nil
		return nil
	}
	cp := *iface
	s.mcastIface = &cp
	return nil
}

func (s *RealSocket) SendTo(dest netip.Addr, port uint16, data []byte) error {
	if dest.IsMulticast() && s.mcastIface != nil && s.mcastIface.IsValid() {
		ifi, err := interfaceByIP(*s.mcastIface)
		if err != nil {
			return apperr.Network(fmt.Sprintf("set multicast interface %s failed: %v", s.mcastIface, err))
		}
		if err := s.pconn.SetMulticastInterface(ifi); err != nil {
			return apperr.Network(fmt.Sprintf("set multicast interface %s failed: %v", s.mcastIface, err))
		}
	}
	raddr := net.UDPAddrFromAddrPort(netip.AddrPortFrom(dest, port))
	if _, err := s.conn.WriteToUDP(data, raddr); err != nil {
		return apperr.Network(fmt.Sprintf("send_to %s:%d failed: %v", dest, port, err))
	}
	return nil
}

func (s *RealSocket) Recv(timeout time.Duration) (*Packet, error) {
	if timeout <= 0 {
		return nil, nil
	}
	if err := s.conn.SetReadDeadline(time.Now().Add(timeout)); err != nil {
		return nil, apperr.Network(fmt.Sprintf("set read deadline failed: %v", err))
	}
	buf := make([]byte, recvBufSize)
	n, raddr, err := s.conn.ReadFromUDPAddrPort(buf)
	if err != nil {
		if errors.Is(err, os.ErrDeadlineExceeded) || errors.Is(err, syscall.EINTR) {
			return nil, nil
		}
		var netErr net.Error
		if errors.As(err, &netErr) && netErr.Timeout() {
			return nil, nil
		}
		return nil, apperr.Network(fmt.Sprintf("recv_from failed: %v", err))
	}
	addr := raddr.Addr().Unmap()
	if !addr.Is4() {
		return nil, apperr.Network(fmt.Sprintf("recv_from returned non-IPv4 address: %s", addr))
	}
	return &Packet{
		Addr:  addr,
		Port:  raddr.Port(),
		Bytes: buf[:n],
	}, nil
}

func (s *RealSocket) IsDone() bool {
	return false
}

// Close closes the UDP socket first and releases the file lock afterwards.
func (s *RealSocket) Close() error {
	var firstErr error
	if s.conn != nil {
		if err := s.conn.Close(); err != nil {
			firstErr = err
		}
		s.conn = nil
	}
	if s.lockFile != nil {
		if err := releaseLock(s.lockFile); err != nil && firstErr == nil {
			firstErr = err
		}
		s.lockFile = nil
	}
	return firstErr
}

// RoutedSourceIPv4 returns the local IPv4 source address the kernel
// selects for traffic destined to dest, without sending any packet.
func RoutedSourceIPv4(dest netip.Addr) (netip.Addr, error) {
	raddr := net.UDPAddrFromAddrPort(netip.AddrPortFrom(dest, EchonetPort))
	conn, err := net.DialUDP("udp4", nil, raddr)
	if err != nil {
		return netip.Addr{}, err
	}
	defer func() { _ = conn.Close() }()
	la, ok := conn.LocalAddr().(*net.UDPAddr)
	if !ok {
		return netip.Addr{}, fmt.Errorf("unexpected local address type %T", conn.LocalAddr())
	}
	addr, ok := netip.AddrFromSlice(la.IP)
	if !ok {
		return netip.Addr{}, fmt.Errorf("local address %s is not an IP address", la.IP)
	}
	return addr.Unmap(), nil
}

func interfaceByIP(target netip.Addr) (*net.Interface, error) {
	ifaces, err := net.Interfaces()
	if err != nil {
		return nil, err
	}
	for i := range ifaces {
		addrs, err := ifaces[i].Addrs()
		if err != nil {
			continue
		}
		for _, a := range addrs {
			ipNet, ok := a.(*net.IPNet)
			if !ok {
				continue
			}
			addr, ok := netip.AddrFromSlice(ipNet.IP)
			if ok && addr.Unmap() == target {
				return &ifaces[i], nil
			}
		}
	}
	return nil, fmt.Errorf("no local network interface has IPv4 address %s", target)
}
