//! enl entry point: clap parsing, tracing init, stdout/stderr, exit codes.
//! See docs/architecture.md (module dependency direction) and docs/spec.md
//! (I/O contract: exit codes, one JSON per command, NDJSON for `listen`).

use std::io::Write;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use clap::error::ErrorKind as ClapErrorKind;
use clap::{Args, Parser, Subcommand};
use serde::Serialize;
use tracing_subscriber::EnvFilter;

use echonet_cli::commands::CommonOpts;
use echonet_cli::error::{AppError, AppResult, ErrKind};
use echonet_cli::transport::{RealSocket, UdpTransport};
use echonet_cli::{codec, commands, output};

/// Stateless one-shot CLI for ECHONET Lite devices over UDP: one JSON
/// object on stdout per command.
#[derive(Debug, Parser)]
#[command(name = "enl", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Multicast discovery (+ optional CIDR sweep).
    ///
    /// Zero hits is not a failure: exits 0 with an empty array.
    Discover {
        /// Also sweep this CIDR range (e.g. 192.168.1.0/24; /20 or longer
        /// prefixes only)
        #[arg(long)]
        cidr: Option<String>,
        #[command(flatten)]
        common: CommonArgs,
    },
    /// Read one or more properties (one frame).
    Get {
        /// Device IPv4 address
        ip: Ipv4Addr,
        /// Target object: class + instance as 6 hex digits (e.g. 013001;
        /// see `discover` output)
        eoj: String,
        /// Property code(s), 2 hex digits each (e.g. 80)
        epc: Vec<String>,
        #[command(flatten)]
        common: CommonArgs,
    },
    /// Write properties from key=value pairs (one frame, one RTT).
    Set {
        /// Device IPv4 address
        ip: Ipv4Addr,
        /// Target object: class + instance as 6 hex digits (e.g. 013001;
        /// see `discover` output)
        eoj: String,
        /// Assignments as EPC=value: dictionary names/numbers for known
        /// EPCs (80=on), or raw hex with a 0x prefix (80=0x30)
        #[arg(value_name = "KEY=VALUE")]
        assignments: Vec<String>,
        /// Send once without waiting for a response (SetI); exit 0 only
        /// means sent
        #[arg(long)]
        nowait: bool,
        #[command(flatten)]
        common: CommonArgs,
    },
    /// Show the set/get/announce property maps with dictionary metadata.
    Describe {
        /// Device IPv4 address
        ip: Ipv4Addr,
        /// Target object: class + instance as 6 hex digits (e.g. 013001;
        /// see `discover` output)
        eoj: String,
        #[command(flatten)]
        common: CommonArgs,
    },
    /// Send a raw frame (arbitrary ESV/EPC/EDT) and print the raw response.
    Raw {
        /// Device IPv4 address
        ip: Ipv4Addr,
        /// Target object: class + instance as 6 hex digits (e.g. 013001;
        /// see `discover` output)
        eoj: String,
        /// Service code: 2 hex digits or a name (e.g. 62/Get, 61/SetC)
        esv: String,
        /// Properties as EPC or EPC=EDT hex (e.g. 80, 81=30ff); may be
        /// omitted
        props: Vec<String>,
        /// Send only; exit without waiting for a response
        #[arg(long)]
        nowait: bool,
        #[command(flatten)]
        common: CommonArgs,
    },
    /// Continuous notification listener.
    ///
    /// The only long-running subcommand: prints one NDJSON line per
    /// notification until interrupted (SIGINT/SIGTERM). The
    /// --timeout-ms option is not used.
    Listen {
        #[command(flatten)]
        common: CommonArgs,
    },
    /// Print the JSON Schema for a command output (or the target list).
    Schema {
        /// Schema target name (omit to list targets)
        command: Option<String>,
    },
}

// `--timeout-ms` bounds both the one-shot lock wait and the response
// collection window (docs/spec.md); `-i` picks the multicast send interface.
#[derive(Debug, Args)]
struct CommonArgs {
    /// One-shot response wait in milliseconds; also bounds the lock wait
    #[arg(long, default_value_t = 2000)]
    timeout_ms: u64,
    /// Local IPv4 address to send multicast from (multihomed hosts)
    #[arg(short = 'i', long = "interface")]
    interface: Option<Ipv4Addr>,
}

/// Stop flag for `listen`; set by the SIGINT/SIGTERM handler on Unix
/// (docs/spec.md: signals stop `listen` with exit 0).
static STOP: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn on_signal(_sig: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

#[cfg(unix)]
fn install_signal_handlers() {
    // SAFETY: `on_signal` only stores to an `AtomicBool`, which is
    // async-signal-safe; `libc::signal` is the registration API used here
    // because the contract keeps signal handling this small (no signal-hook
    // dependency). The previous handler return value is intentionally ignored.
    unsafe {
        libc::signal(libc::SIGINT, on_signal as *const () as usize);
        libc::signal(libc::SIGTERM, on_signal as *const () as usize);
    }
}

#[cfg(not(unix))]
fn install_signal_handlers() {
    // No-op off Unix: `libc` is only a `cfg(unix)` dependency (Cargo.toml),
    // and docs/spec.md defines no Windows signal contract beyond the bind
    // fallback in transport.rs, so the default termination behaviour applies.
}

fn main() {
    std::process::exit(run())
}

fn run() -> i32 {
    // Logs go to stderr (RUST_LOG via EnvFilter); stdout carries JSON only
    // (docs/spec.md I/O contract, docs/architecture.md).
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .init();

    // Parse via try_parse so clap errors follow the same I/O contract as
    // every other failure (docs/spec.md): help/version go to stdout with
    // exit 0, and any other argument error becomes one line of argument
    // error JSON on stderr with exit 2, instead of clap prose. A bad IPv4
    // `ip`/`-i` value therefore also lands here and exits 2.
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            let outcome = classify_clap_error(&e);
            let code = outcome.exit_code();
            match outcome {
                ClapErrorOutcome::HelpOrVersion => {
                    // clap streams help/version renderings to stdout itself;
                    // a write failure is logged, not turned into a second error.
                    if let Err(io_err) = e.print() {
                        tracing::error!("failed to print clap help/version: {io_err}");
                    }
                }
                ClapErrorOutcome::ArgumentError(json) => {
                    eprintln!("{json}");
                }
            }
            return code;
        }
    };

    match dispatch(cli) {
        Ok(Some(json)) => {
            println!("{json}");
            0
        }
        // `listen` already emitted its NDJSON lines during dispatch.
        Ok(None) => 0,
        Err(e) => {
            eprintln!("{}", error_envelope_json(&e));
            e.exit_code()
        }
    }
}

/// Fallback single-line error JSON when serializing an error envelope
/// itself fails (docs/spec.md: failures are always one JSON line on stderr).
const ERROR_JSON_FALLBACK: &str =
    "{\"error\":{\"kind\":\"network\",\"detail\":\"failed to serialize error\"}}";

fn error_envelope_json(error: &AppError) -> String {
    serde_json::to_string(&error.to_envelope()).unwrap_or_else(|_| ERROR_JSON_FALLBACK.to_string())
}

/// What `run()` should do with a clap parse error, decided in exactly one
/// place so the mapping is unit-testable without capturing stdout/stderr
/// or running `run()` itself.
enum ClapErrorOutcome {
    /// `--help` / `--version`: clap's rendering goes to stdout, exit 0.
    HelpOrVersion,
    /// Any other parse error: this single-line argument-error JSON goes to
    /// stderr, exit 2 (`ErrKind::Argument`). Newlines inside the clap
    /// message are JSON-escaped, so the line stays one line.
    ArgumentError(String),
}

impl ClapErrorOutcome {
    fn exit_code(&self) -> i32 {
        match self {
            ClapErrorOutcome::HelpOrVersion => 0,
            ClapErrorOutcome::ArgumentError(_) => ErrKind::Argument.exit_code(),
        }
    }
}

fn classify_clap_error(err: &clap::Error) -> ClapErrorOutcome {
    match err.kind() {
        ClapErrorKind::DisplayHelp | ClapErrorKind::DisplayVersion => {
            ClapErrorOutcome::HelpOrVersion
        }
        _ => ClapErrorOutcome::ArgumentError(error_envelope_json(&AppError::new(
            ErrKind::Argument,
            err.to_string(),
        ))),
    }
}

/// Serialize one output value to a compact JSON string. Serialization
/// failure is a network-kind error (exit 5) rather than a panic: production
/// code in this crate does not unwrap/expect (docs/architecture.md).
fn print_json<T: Serialize>(value: &T) -> AppResult<String> {
    serde_json::to_string(value)
        .map_err(|e| AppError::network(format!("failed to serialize output: {e}")))
}

fn common_opts(common: &CommonArgs) -> CommonOpts {
    CommonOpts {
        timeout_ms: common.timeout_ms,
        interface: common.interface,
    }
}

/// One-shot socket on 0.0.0.0:3610 (devices reply to port 3610; serialized
/// with a file lock, docs/spec.md). Non-listen commands apply the requested
/// multicast interface immediately after creation.
fn one_shot_socket(common: &CommonArgs) -> AppResult<RealSocket> {
    let mut transport = RealSocket::one_shot(Duration::from_millis(common.timeout_ms))?;
    transport.set_multicast_interface(common.interface)?;
    Ok(transport)
}

/// Ephemeral-port socket for `--nowait` sends: no reply is awaited on 3610,
/// so no file lock is needed (docs/spec.md).
fn ephemeral_socket(common: &CommonArgs) -> AppResult<RealSocket> {
    let mut transport = RealSocket::ephemeral()?;
    transport.set_multicast_interface(common.interface)?;
    Ok(transport)
}

/// Dispatch one subcommand. Returns the JSON string for `run()` to print,
/// or `None` for `listen`, which streams NDJSON itself (one line per
/// notification, flushed per line; docs/spec.md).
///
/// String inputs (EOJ/EPC/assignments/props/ESV) are validated via the
/// `commands::parse_*` helpers (and `codec::parse_esv`) *before* any socket
/// is created, so invalid input reports Usage (exit 1) without touching
/// port 3610 or taking the lock.
fn dispatch(cli: Cli) -> AppResult<Option<String>> {
    match cli.command {
        Command::Schema { command } => match command {
            None => {
                let targets = output::SchemaTargetsOutput {
                    targets: output::SCHEMA_TARGETS
                        .iter()
                        .map(|target| target.to_string())
                        .collect(),
                };
                Ok(Some(print_json(&targets)?))
            }
            Some(target) => match output::schema_for(&target) {
                Some(schema) => Ok(Some(print_json(&schema)?)),
                None => Err(AppError::usage(format!("unknown schema target: {target}"))),
            },
        },
        Command::Discover { cidr, common } => {
            // Validate the CIDR before creating the socket/file lock, so an
            // invalid CIDR reports Usage (exit 1) ahead of any lock
            // contention on port 3610 (docs/spec.md). `discover` re-parses
            // the same string; that duplicate parse is cheap and idempotent.
            if let Some(cidr) = cidr.as_deref() {
                commands::parse_cidr(cidr)?;
            }
            let opts = common_opts(&common);
            let mut transport = one_shot_socket(&common)?;
            let out = commands::discover(&mut transport, cidr.as_deref(), &opts)?;
            Ok(Some(print_json(&out)?))
        }
        Command::Get {
            ip,
            eoj,
            epc,
            common,
        } => {
            let eoj = commands::parse_eoj_arg(&eoj)?;
            let mut epcs = Vec::with_capacity(epc.len());
            for raw_epc in &epc {
                epcs.push(commands::parse_epc_arg(raw_epc)?);
            }
            let opts = common_opts(&common);
            let mut transport = one_shot_socket(&common)?;
            let out = commands::get(&mut transport, ip, eoj, &epcs, &opts)?;
            Ok(Some(print_json(&out)?))
        }
        Command::Set {
            ip,
            eoj,
            assignments,
            nowait,
            common,
        } => {
            let eoj = commands::parse_eoj_arg(&eoj)?;
            let mut parsed = Vec::with_capacity(assignments.len());
            for assignment in &assignments {
                parsed.push(commands::parse_assignment(assignment)?);
            }
            let opts = common_opts(&common);
            // `--nowait` sends SetI on an ephemeral port without waiting for
            // a reply, so it needs neither the 3610 bind nor the lock
            // (docs/spec.md).
            let mut transport = if nowait {
                ephemeral_socket(&common)?
            } else {
                one_shot_socket(&common)?
            };
            let out = commands::set(&mut transport, ip, eoj, &parsed, nowait, &opts)?;
            Ok(Some(print_json(&out)?))
        }
        Command::Describe { ip, eoj, common } => {
            let eoj = commands::parse_eoj_arg(&eoj)?;
            let opts = common_opts(&common);
            let mut transport = one_shot_socket(&common)?;
            let out = commands::describe(&mut transport, ip, eoj, &opts)?;
            Ok(Some(print_json(&out)?))
        }
        Command::Raw {
            ip,
            eoj,
            esv,
            props,
            nowait,
            common,
        } => {
            let eoj = commands::parse_eoj_arg(&eoj)?;
            let esv = codec::parse_esv(&esv).map_err(AppError::usage)?;
            let mut parsed = Vec::with_capacity(props.len());
            for prop in &props {
                parsed.push(commands::parse_raw_prop(prop)?);
            }
            let opts = common_opts(&common);
            let mut transport = if nowait {
                ephemeral_socket(&common)?
            } else {
                one_shot_socket(&common)?
            };
            let out = commands::raw(&mut transport, ip, eoj, esv, &parsed, nowait, &opts)?;
            Ok(Some(print_json(&out)?))
        }
        Command::Listen { common } => {
            install_signal_handlers();
            let mut transport = RealSocket::listener(common.interface)?;
            // NDJSON: one line per notification, flushed per line so
            // consumers see frames promptly (docs/spec.md). A write failure
            // cannot be returned through this callback, so it is logged and
            // listening continues.
            let mut emit = |frame: output::FrameOutput| match serde_json::to_string(&frame) {
                Ok(line) => {
                    let stdout = std::io::stdout();
                    let mut locked = stdout.lock();
                    if let Err(e) = writeln!(locked, "{line}") {
                        tracing::error!("failed to write listen frame to stdout: {e}");
                    } else if let Err(e) = locked.flush() {
                        tracing::error!("failed to flush listen frame to stdout: {e}");
                    }
                }
                Err(e) => {
                    tracing::error!("failed to serialize listen frame: {e}");
                }
            };
            commands::listen(&mut transport, &STOP, &mut emit)?;
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser as _;

    use super::*;

    fn parse(args: &[&str]) -> Cli {
        Cli::try_parse_from(args).expect("test arguments should parse")
    }

    fn timeout_ms(cli: &Cli) -> u64 {
        match &cli.command {
            Command::Discover { common, .. }
            | Command::Get { common, .. }
            | Command::Set { common, .. }
            | Command::Describe { common, .. }
            | Command::Raw { common, .. }
            | Command::Listen { common } => common.timeout_ms,
            Command::Schema { .. } => panic!("schema has no common args"),
        }
    }

    fn interface(cli: &Cli) -> Option<Ipv4Addr> {
        match &cli.command {
            Command::Discover { common, .. }
            | Command::Get { common, .. }
            | Command::Set { common, .. }
            | Command::Describe { common, .. }
            | Command::Raw { common, .. }
            | Command::Listen { common } => common.interface,
            Command::Schema { .. } => panic!("schema has no common args"),
        }
    }

    #[test]
    fn parses_discover_minimal_and_with_cidr() {
        let cli = parse(&["enl", "discover"]);
        match &cli.command {
            Command::Discover { cidr, .. } => assert_eq!(*cidr, None),
            other => panic!("expected discover, got {other:?}"),
        }
        let cli = parse(&["enl", "discover", "--cidr", "192.168.0.0/24"]);
        match &cli.command {
            Command::Discover { cidr, .. } => {
                assert_eq!(cidr.as_deref(), Some("192.168.0.0/24"))
            }
            other => panic!("expected discover, got {other:?}"),
        }
    }

    #[test]
    fn parses_get_minimal_with_multiple_epcs() {
        let cli = parse(&["enl", "get", "192.0.2.1", "013001", "80", "81"]);
        match &cli.command {
            Command::Get { ip, eoj, epc, .. } => {
                assert_eq!(*ip, Ipv4Addr::new(192, 0, 2, 1));
                assert_eq!(eoj.as_str(), "013001");
                assert_eq!(
                    epc.iter().map(String::as_str).collect::<Vec<_>>(),
                    ["80", "81"]
                );
            }
            other => panic!("expected get, got {other:?}"),
        }
    }

    #[test]
    fn parses_set_minimal_and_nowait() {
        let cli = parse(&["enl", "set", "192.0.2.1", "013001", "80=on", "81=0x30ff"]);
        match &cli.command {
            Command::Set {
                assignments,
                nowait,
                ..
            } => {
                assert_eq!(
                    assignments.iter().map(String::as_str).collect::<Vec<_>>(),
                    ["80=on", "81=0x30ff"]
                );
                assert!(!nowait);
            }
            other => panic!("expected set, got {other:?}"),
        }
        let cli = parse(&["enl", "set", "192.0.2.1", "013001", "80=on", "--nowait"]);
        match &cli.command {
            Command::Set { nowait, .. } => assert!(nowait),
            other => panic!("expected set, got {other:?}"),
        }
    }

    #[test]
    fn parses_describe_minimal() {
        let cli = parse(&["enl", "describe", "192.0.2.1", "013001"]);
        match &cli.command {
            Command::Describe { ip, eoj, .. } => {
                assert_eq!(*ip, Ipv4Addr::new(192, 0, 2, 1));
                assert_eq!(eoj.as_str(), "013001");
            }
            other => panic!("expected describe, got {other:?}"),
        }
    }

    #[test]
    fn parses_raw_minimal_without_props_and_with_props() {
        // `raw <ip> <eoj> <esv> [props...]`: props may be omitted (docs/spec.md).
        let cli = parse(&["enl", "raw", "192.0.2.1", "013001", "62"]);
        match &cli.command {
            Command::Raw { esv, props, .. } => {
                assert_eq!(esv.as_str(), "62");
                assert!(props.is_empty());
            }
            other => panic!("expected raw, got {other:?}"),
        }
        let cli = parse(&[
            "enl",
            "raw",
            "192.0.2.1",
            "013001",
            "62",
            "80",
            "81=30ff",
            "--nowait",
        ]);
        match &cli.command {
            Command::Raw {
                esv, props, nowait, ..
            } => {
                assert_eq!(esv.as_str(), "62");
                assert_eq!(
                    props.iter().map(String::as_str).collect::<Vec<_>>(),
                    ["80", "81=30ff"]
                );
                assert!(nowait);
            }
            other => panic!("expected raw, got {other:?}"),
        }
    }

    #[test]
    fn parses_listen_and_schema_minimal_forms() {
        let cli = parse(&["enl", "listen"]);
        assert!(matches!(cli.command, Command::Listen { .. }));

        let cli = parse(&["enl", "schema"]);
        match &cli.command {
            Command::Schema { command } => assert_eq!(*command, None),
            other => panic!("expected schema, got {other:?}"),
        }
        let cli = parse(&["enl", "schema", "get"]);
        match &cli.command {
            Command::Schema { command } => {
                assert_eq!(command.as_deref(), Some("get"))
            }
            other => panic!("expected schema, got {other:?}"),
        }
    }

    #[test]
    fn timeout_ms_defaults_to_2000_and_reflects_flag() {
        let cli = parse(&["enl", "get", "192.0.2.1", "013001", "80"]);
        assert_eq!(timeout_ms(&cli), 2000);

        let cli = parse(&[
            "enl",
            "get",
            "192.0.2.1",
            "013001",
            "80",
            "--timeout-ms",
            "500",
        ]);
        assert_eq!(timeout_ms(&cli), 500);

        let cli = parse(&["enl", "discover", "--timeout-ms", "250"]);
        assert_eq!(timeout_ms(&cli), 250);
    }

    #[test]
    fn interface_parses_via_short_and_long_flags() {
        let cli = parse(&["enl", "listen"]);
        assert_eq!(interface(&cli), None);

        let cli = parse(&["enl", "listen", "-i", "192.0.2.254"]);
        assert_eq!(interface(&cli), Some(Ipv4Addr::new(192, 0, 2, 254)));

        let cli = parse(&["enl", "discover", "--interface", "192.0.2.253"]);
        assert_eq!(interface(&cli), Some(Ipv4Addr::new(192, 0, 2, 253)));
    }

    #[test]
    fn invalid_ipv4_ip_fails_clap_parse() {
        // `ip` uses clap's Ipv4Addr parser, so a bad address is a clap
        // argument error (exit 2), not an enl-detected Usage error
        // (docs/spec.md exit-code table).
        assert!(Cli::try_parse_from(["enl", "get", "999.0.0.1", "013001", "80"]).is_err());
        assert!(Cli::try_parse_from(["enl", "listen", "-i", "999.0.0.1"]).is_err());
    }

    #[test]
    fn help_text_hides_internal_references() {
        // The doc comments on `Cli` / its variants double as clap help
        // text, so development-only notes (source file names, in-repo doc
        // paths) must not leak into what `--help` prints to users.
        use clap::CommandFactory as _;

        let help = Cli::command().render_help().to_string();
        assert!(!help.contains("error.rs"), "help leaked error.rs:\n{help}");
        assert!(
            !help.contains("docs/spec.md"),
            "help leaked docs/spec.md:\n{help}"
        );
        assert!(
            !help.contains("Exit codes:"),
            "exit-code table belongs in docs/spec.md / README, not --help:\n{help}"
        );
        assert!(
            !help.contains("SIGINT"),
            "listen detail belongs in listen --help, not the summary list:\n{help}"
        );
    }

    #[test]
    fn subcommand_help_describes_arguments_and_options() {
        // A recipient handed the bare binary (no README/spec) must be
        // able to learn every argument's format and every option's
        // effect from `--help` alone, so each subcommand help carries
        // at least one format/effect phrase per argument kind.
        use clap::CommandFactory as _;

        let cases: [(&str, &[&str]); 6] = [
            ("discover", &["/20", "CIDR"]),
            ("get", &["6 hex digits", "2 hex digits"]),
            ("set", &["6 hex digits", "KEY=VALUE", "0x"]),
            ("describe", &["6 hex digits"]),
            ("raw", &["6 hex digits", "hex digits or a name", "EPC=EDT"]),
            ("listen", &["SIGINT", "not used"]),
        ];
        let mut cmd = Cli::command();
        for (name, phrases) in cases {
            let sub = cmd
                .find_subcommand_mut(name)
                .unwrap_or_else(|| panic!("subcommand {name} should exist"));
            let rendered = sub.render_long_help().to_string();
            for phrase in phrases {
                assert!(
                    rendered.contains(phrase),
                    "{name} --help should mention {phrase:?}:\n{rendered}"
                );
            }
        }
    }

    #[test]
    fn discover_summary_is_short_detail_stays_in_long_help() {
        // The one-line summary appears in the top-level command list, so
        // it stays a plain description; the zero-hits contract detail
        // belongs to `discover --help` only.
        use clap::CommandFactory as _;

        let top = Cli::command().render_help().to_string();
        assert!(
            !top.contains("Zero hits"),
            "top-level summary leaked discover detail:\n{top}"
        );

        let mut cmd = Cli::command();
        let sub = cmd
            .find_subcommand_mut("discover")
            .expect("discover exists");
        let long = sub.render_long_help().to_string();
        assert!(
            long.contains("Multicast discovery (+ optional CIDR sweep)."),
            "discover long help should lead with the summary:\n{long}"
        );
        assert!(
            long.contains("Zero hits"),
            "discover long help should keep the zero-hits detail:\n{long}"
        );
    }

    #[test]
    fn clap_help_and_version_classify_as_stdout_exit_0() {
        for args in [["enl", "--help"], ["enl", "--version"]] {
            let err = Cli::try_parse_from(args).expect_err("help/version is an Err");
            assert!(
                matches!(
                    err.kind(),
                    ClapErrorKind::DisplayHelp | ClapErrorKind::DisplayVersion
                ),
                "args {args:?} should be a clap display kind"
            );
            let outcome = classify_clap_error(&err);
            assert!(
                matches!(outcome, ClapErrorOutcome::HelpOrVersion),
                "args {args:?} should classify as help/version"
            );
            assert_eq!(outcome.exit_code(), 0);
        }
    }

    #[test]
    fn clap_argument_error_classifies_as_single_line_argument_json_exit_2() {
        let err = Cli::try_parse_from(["enl", "get", "999.0.0.1", "013001", "80"])
            .expect_err("bad IPv4 ip should be a clap error");
        let expected_detail = err.to_string();
        let outcome = classify_clap_error(&err);
        assert_eq!(outcome.exit_code(), 2);
        match outcome {
            ClapErrorOutcome::ArgumentError(json) => {
                assert!(!json.contains('\n'), "error JSON must be one line");
                let value: serde_json::Value =
                    serde_json::from_str(&json).expect("error JSON should parse");
                assert_eq!(value["error"]["kind"], "argument");
                assert_eq!(value["error"]["detail"], expected_detail);
            }
            ClapErrorOutcome::HelpOrVersion => {
                panic!("bad IPv4 ip must not classify as help/version")
            }
        }
    }

    #[test]
    fn clap_other_errors_fall_into_argument_error_exit_2() {
        // Missing subcommand and unknown/incomplete arguments are neither
        // --help nor --version, so they take the argument-error JSON path
        // (exit 2), never clap prose and never the dispatch error path.
        let cases: [&[&str]; 3] = [&["enl"], &["enl", "bogus"], &["enl", "get", "192.0.2.1"]];
        for args in cases {
            let err = Cli::try_parse_from(args).expect_err("incomplete args should err");
            let outcome = classify_clap_error(&err);
            assert!(
                matches!(outcome, ClapErrorOutcome::ArgumentError(_)),
                "args {args:?} should classify as argument error"
            );
            assert_eq!(outcome.exit_code(), 2);
        }
    }
}
