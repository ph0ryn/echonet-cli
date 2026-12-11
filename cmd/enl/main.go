// Command enl is a stateless one-shot CLI for ECHONET Lite devices over IPv4 UDP.
package main

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/netip"
	"os"
	"os/signal"
	"strings"
	"syscall"

	"github.com/ph0ryn/echonet-cli/internal/apperr"
	"github.com/ph0ryn/echonet-cli/internal/codec"
	"github.com/ph0ryn/echonet-cli/internal/commands"
	"github.com/ph0ryn/echonet-cli/internal/output"
	"github.com/ph0ryn/echonet-cli/internal/transport"
	"github.com/spf13/cobra"
)

var version = "0.1.1"

const fallbackErrorJSON = `{"error":{"kind":"network","detail":"failed to serialize error"}}`

func main() {
	os.Exit(run(os.Args[1:], os.Stdout, os.Stderr))
}

func initLogger(stderr io.Writer) {
	level := slog.LevelWarn
	raw := strings.TrimSpace(os.Getenv("ENL_LOG"))
	switch strings.ToLower(raw) {
	case "debug":
		level = slog.LevelDebug
	case "info":
		level = slog.LevelInfo
	case "warn", "warning", "":
		level = slog.LevelWarn
	case "error":
		level = slog.LevelError
	}
	slog.SetDefault(slog.New(slog.NewTextHandler(stderr, &slog.HandlerOptions{Level: level})))
}

func writeErrorJSON(w io.Writer, err *apperr.AppError) {
	b, marshalErr := json.Marshal(output.FromAppError(err))
	if marshalErr != nil {
		_, _ = fmt.Fprintln(w, fallbackErrorJSON)
		return
	}
	_, _ = fmt.Fprintln(w, string(b))
}

func writeJSON(w io.Writer, v any) error {
	b, err := json.Marshal(v)
	if err != nil {
		return apperr.Network(fmt.Sprintf("failed to serialize output: %v", err))
	}
	_, err = fmt.Fprintln(w, string(b))
	if err != nil {
		return apperr.Network(fmt.Sprintf("failed to write output: %v", err))
	}
	return nil
}

type commonFlags struct {
	timeoutMS uint64
	ifaceStr  string
}

func (f *commonFlags) bind(cmd *cobra.Command) {
	cmd.Flags().Uint64Var(&f.timeoutMS, "timeout-ms", 2000, "One-shot response wait in milliseconds; also bounds the lock wait")
	cmd.Flags().StringVarP(&f.ifaceStr, "interface", "i", "", "Local IPv4 address to send multicast from (multihomed hosts)")
}

func (f *commonFlags) opts() (commands.CommonOpts, error) {
	opts := commands.CommonOpts{TimeoutMS: f.timeoutMS}
	if f.ifaceStr != "" {
		addr, err := netip.ParseAddr(f.ifaceStr)
		if err != nil || !addr.Is4() {
			return commands.CommonOpts{}, apperr.Argument(fmt.Sprintf("invalid IPv4 address for --interface: %q", f.ifaceStr))
		}
		opts.Interface = &addr
	}
	return opts, nil
}

func parseIPv4Arg(s string) (netip.Addr, error) {
	addr, err := netip.ParseAddr(s)
	if err != nil || !addr.Is4() {
		return netip.Addr{}, apperr.Argument(fmt.Sprintf("invalid IPv4 address %q", s))
	}
	return addr, nil
}

func openOneShot(opts commands.CommonOpts, dest netip.Addr) (*transport.RealSocket, error) {
	bindIP := opts.Interface
	if bindIP == nil {
		// Bind the routed source address for dest so unicast responses
		// are delivered to this socket even while `listen` is running.
		if src, err := transport.RoutedSourceIPv4(dest); err == nil {
			bindIP = &src
		}
	}
	sock, err := transport.NewOneShot(opts.Timeout(), bindIP)
	if err != nil {
		return nil, err
	}
	if err := sock.SetMulticastInterface(opts.Interface); err != nil {
		_ = sock.Close()
		return nil, err
	}
	return sock, nil
}

func openEphemeral(opts commands.CommonOpts) (*transport.RealSocket, error) {
	sock, err := transport.NewEphemeral()
	if err != nil {
		return nil, err
	}
	if err := sock.SetMulticastInterface(opts.Interface); err != nil {
		_ = sock.Close()
		return nil, err
	}
	return sock, nil
}

func newRootCmd(stdout, stderr io.Writer) *cobra.Command {
	root := &cobra.Command{
		Use:           "enl",
		Short:         "Stateless one-shot CLI for ECHONET Lite devices over IPv4 UDP",
		Long:          "Stateless one-shot CLI for ECHONET Lite devices over IPv4 UDP: prints one JSON object on stdout per command (NDJSON for listen).",
		Version:       version,
		SilenceUsage:  true,
		SilenceErrors: true,
	}
	root.SetOut(stdout)
	root.SetErr(stderr)

	root.AddCommand(
		newDiscoverCmd(stdout),
		newGetCmd(stdout),
		newSetCmd(stdout),
		newDescribeCmd(stdout),
		newRawCmd(stdout),
		newListenCmd(stdout),
		newSchemaCmd(stdout),
	)
	return root
}

func newDiscoverCmd(stdout io.Writer) *cobra.Command {
	var (
		cidr   string
		common commonFlags
	)
	cmd := &cobra.Command{
		Use:   "discover",
		Short: "Multicast discovery (+ optional CIDR sweep)",
		Long: "Multicast discovery (+ optional CIDR sweep).\n\n" +
			"Zero hits is not a failure: exits 0 with an empty nodes array.\n" +
			"Some devices ignore multicast Get(0xD6); when nothing answers, pass\n" +
			"--cidr with your local prefix (e.g. --cidr 192.168.0.0/24) to sweep the subnet.",
		Args: cobra.NoArgs,
		RunE: func(_ *cobra.Command, _ []string) error {
			opts, err := common.opts()
			if err != nil {
				return err
			}
			if cidr != "" {
				if _, err := commands.ParseCIDR(cidr); err != nil {
					return err
				}
			}
			sock, err := openOneShot(opts, transport.MulticastAddr)
			if err != nil {
				return err
			}
			defer func() { _ = sock.Close() }()
			out, err := commands.Discover(sock, cidr, opts)
			if err != nil {
				return err
			}
			return writeJSON(stdout, out)
		},
	}
	cmd.Flags().StringVar(&cidr, "cidr", "", "Also sweep this CIDR range (e.g. 192.168.1.0/24; /20 or longer prefixes only)")
	common.bind(cmd)
	return cmd
}

func newGetCmd(stdout io.Writer) *cobra.Command {
	var common commonFlags
	cmd := &cobra.Command{
		Use:   "get <ip> <eoj> <epc>...",
		Short: "Read one or more properties (one frame)",
		Long:  "Read one or more properties in a single UDP frame.\n\n<ip> is an IPv4 address, <eoj> is 6 hex digits (e.g. 013001), and each <epc> is 2 hex digits (e.g. 80).",
		Args:  cobra.MinimumNArgs(3),
		RunE: func(_ *cobra.Command, args []string) error {
			opts, err := common.opts()
			if err != nil {
				return err
			}
			ip, err := parseIPv4Arg(args[0])
			if err != nil {
				return err
			}
			eoj, err := codec.ParseEOJ(args[1])
			if err != nil {
				return apperr.Usage(err.Error())
			}
			epcs := make([]byte, 0, len(args)-2)
			for _, raw := range args[2:] {
				epc, err := codec.ParseEPC(raw)
				if err != nil {
					return apperr.Usage(err.Error())
				}
				epcs = append(epcs, epc)
			}
			sock, err := openOneShot(opts, ip)
			if err != nil {
				return err
			}
			defer func() { _ = sock.Close() }()
			out, err := commands.Get(sock, ip, eoj, epcs, opts)
			if err != nil {
				return err
			}
			return writeJSON(stdout, out)
		},
	}
	common.bind(cmd)
	return cmd
}

func newSetCmd(stdout io.Writer) *cobra.Command {
	var (
		nowait bool
		common commonFlags
	)
	cmd := &cobra.Command{
		Use:   "set <ip> <eoj> <key=value>...",
		Short: "Write properties from key=value pairs (one frame, one RTT)",
		Long:  "Write one or more properties in a single UDP frame.\n\nKeys are 2-digit hex EPCs. Values use 0x-prefixed raw hex first, then dictionary names/numbers for known EPCs (e.g. 80=on, b3=25), or raw hex for unknown EPCs.",
		Args:  cobra.MinimumNArgs(3),
		RunE: func(_ *cobra.Command, args []string) error {
			opts, err := common.opts()
			if err != nil {
				return err
			}
			ip, err := parseIPv4Arg(args[0])
			if err != nil {
				return err
			}
			eoj, err := codec.ParseEOJ(args[1])
			if err != nil {
				return apperr.Usage(err.Error())
			}
			assignments := make([]commands.Assignment, 0, len(args)-2)
			for _, raw := range args[2:] {
				a, err := commands.ParseAssignment(raw)
				if err != nil {
					return err
				}
				assignments = append(assignments, a)
			}
			var sock *transport.RealSocket
			if nowait {
				sock, err = openEphemeral(opts)
			} else {
				sock, err = openOneShot(opts, ip)
			}
			if err != nil {
				return err
			}
			defer func() { _ = sock.Close() }()
			out, err := commands.Set(sock, ip, eoj, assignments, nowait, opts)
			if err != nil {
				return err
			}
			return writeJSON(stdout, out)
		},
	}
	cmd.Flags().BoolVar(&nowait, "nowait", false, "Send once without waiting for a response (SetI); exit 0 only means sent")
	common.bind(cmd)
	return cmd
}

func newDescribeCmd(stdout io.Writer) *cobra.Command {
	var common commonFlags
	cmd := &cobra.Command{
		Use:   "describe <ip> <eoj>",
		Short: "Show the set/get/announce property maps with dictionary metadata",
		Long:  "Fetch property maps (0x9D / 0x9E / 0x9F) and annotate known EPCs with name, value type, and allowed values or range.",
		Args:  cobra.ExactArgs(2),
		RunE: func(_ *cobra.Command, args []string) error {
			opts, err := common.opts()
			if err != nil {
				return err
			}
			ip, err := parseIPv4Arg(args[0])
			if err != nil {
				return err
			}
			eoj, err := codec.ParseEOJ(args[1])
			if err != nil {
				return apperr.Usage(err.Error())
			}
			sock, err := openOneShot(opts, ip)
			if err != nil {
				return err
			}
			defer func() { _ = sock.Close() }()
			out, err := commands.Describe(sock, ip, eoj, opts)
			if err != nil {
				return err
			}
			return writeJSON(stdout, out)
		},
	}
	common.bind(cmd)
	return cmd
}

func newRawCmd(stdout io.Writer) *cobra.Command {
	var (
		nowait bool
		common commonFlags
	)
	cmd := &cobra.Command{
		Use:   "raw <ip> <eoj> <esv> [props...]",
		Short: "Send a raw frame (arbitrary ESV/EPC/EDT) and print the raw response",
		Long:  "Send a raw frame with an arbitrary ESV (2 hex digits or service name like 62/Get, 61/SetC) and optional EPC or EPC=HEX properties.\n\nSNA responses are returned as normal output rather than errors.",
		Args:  cobra.MinimumNArgs(3),
		RunE: func(_ *cobra.Command, args []string) error {
			opts, err := common.opts()
			if err != nil {
				return err
			}
			ip, err := parseIPv4Arg(args[0])
			if err != nil {
				return err
			}
			eoj, err := codec.ParseEOJ(args[1])
			if err != nil {
				return apperr.Usage(err.Error())
			}
			esv, err := codec.ParseESV(args[2])
			if err != nil {
				return apperr.Usage(err.Error())
			}
			props := make([]codec.Property, 0, len(args)-3)
			for _, raw := range args[3:] {
				p, err := commands.ParseRawProp(raw)
				if err != nil {
					return err
				}
				props = append(props, p)
			}
			var sock *transport.RealSocket
			if nowait {
				sock, err = openEphemeral(opts)
			} else {
				sock, err = openOneShot(opts, ip)
			}
			if err != nil {
				return err
			}
			defer func() { _ = sock.Close() }()
			out, err := commands.Raw(sock, ip, eoj, esv, props, nowait, opts)
			if err != nil {
				return err
			}
			return writeJSON(stdout, out)
		},
	}
	cmd.Flags().BoolVar(&nowait, "nowait", false, "Send only; exit without waiting for a response")
	common.bind(cmd)
	return cmd
}

func newListenCmd(stdout io.Writer) *cobra.Command {
	var common commonFlags
	cmd := &cobra.Command{
		Use:   "listen",
		Short: "Continuous notification listener",
		Long:  "Continuous notification listener.\n\nThe only long-running subcommand: prints one NDJSON line per notification until interrupted (SIGINT/SIGTERM) and replies INFC_Res to INFC. The --timeout-ms option is not used.",
		Args:  cobra.NoArgs,
		RunE: func(_ *cobra.Command, _ []string) error {
			opts, err := common.opts()
			if err != nil {
				return err
			}
			sock, err := transport.NewListener(opts.Interface)
			if err != nil {
				return err
			}
			defer func() { _ = sock.Close() }()

			ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
			defer stop()

			bw := bufio.NewWriter(stdout)
			return commands.Listen(ctx, sock, func(frame output.FrameOutput) {
				b, marshalErr := json.Marshal(frame)
				if marshalErr != nil {
					slog.Error("failed to serialize listen frame", "error", marshalErr)
					return
				}
				if _, wErr := fmt.Fprintln(bw, string(b)); wErr != nil {
					slog.Error("failed to write listen frame", "error", wErr)
					return
				}
				if fErr := bw.Flush(); fErr != nil {
					slog.Error("failed to flush listen frame", "error", fErr)
				}
			})
		},
	}
	common.bind(cmd)
	return cmd
}

func newSchemaCmd(stdout io.Writer) *cobra.Command {
	return &cobra.Command{
		Use:   "schema [target]",
		Short: "Print the JSON Schema for a command output (or the target list)",
		Long:  "Print the draft 2020-12 JSON Schema for a command output or stderr error envelope. Omit [target] to list valid targets.",
		Args:  cobra.MaximumNArgs(1),
		RunE: func(_ *cobra.Command, args []string) error {
			if len(args) == 0 {
				return writeJSON(stdout, output.SchemaTargetsOutput{Targets: output.SchemaTargets})
			}
			s, ok, err := output.SchemaFor(args[0])
			if err != nil {
				return apperr.Network(fmt.Sprintf("failed to build schema: %v", err))
			}
			if !ok {
				return apperr.Usage(fmt.Sprintf("unknown schema target: %s", args[0]))
			}
			return writeJSON(stdout, s)
		},
	}
}

func run(args []string, stdout, stderr io.Writer) int {
	initLogger(stderr)
	root := newRootCmd(stdout, stderr)
	root.SetArgs(args)
	if err := root.Execute(); err != nil {
		var appErr *apperr.AppError
		if errors.As(err, &appErr) {
			writeErrorJSON(stderr, appErr)
			return appErr.ExitCode()
		}
		// Any other error from cobra (unknown flag, missing args, etc.) is an Argument error (exit 2).
		argErr := apperr.Argument(err.Error())
		writeErrorJSON(stderr, argErr)
		return argErr.ExitCode()
	}
	return 0
}
