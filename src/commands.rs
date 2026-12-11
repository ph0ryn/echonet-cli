//! Subcommand implementations, depending only on the `UdpTransport` trait.
//!
//! All request frames use the controller EOJ (`05FF01`) as SEOJ and the
//! deadline is `start + CommonOpts::timeout()`; `recv` is always handed the
//! remaining time. The adoption rules shared by the one-shot commands live
//! in [`transact`].

use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::codec::{
    self, generate_tid, Eoj, Esv, Frame, Property, CONTROLLER_EOJ, NODE_PROFILE_EOJ,
};
use crate::error::{AppError, AppResult};
use crate::output::{
    DescribeOutput, DiscoverNode, DiscoverOutput, FrameOutput, GetOutput, PropInfo, PropertyOutput,
    RawOutput, SetOutput,
};
use crate::spec::{self, ValueType};
use crate::transport::{UdpTransport, ECHONET_PORT, MULTICAST_ADDR};

// ---------------------------------------------------------------------------
// Common options
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommonOpts {
    pub timeout_ms: u64,
    pub interface: Option<Ipv4Addr>,
}

impl CommonOpts {
    pub fn timeout(&self) -> Duration {
        Duration::from_millis(self.timeout_ms)
    }
}

impl Default for CommonOpts {
    fn default() -> Self {
        CommonOpts {
            timeout_ms: 2000,
            interface: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Argument parsing helpers (string -> typed, failures are Usage errors)
// ---------------------------------------------------------------------------

pub fn parse_eoj_arg(s: &str) -> AppResult<Eoj> {
    codec::parse_eoj(s).map_err(AppError::usage)
}

pub fn parse_epc_arg(s: &str) -> AppResult<u8> {
    codec::parse_epc(s).map_err(AppError::usage)
}

pub fn parse_assignment(s: &str) -> AppResult<(u8, String)> {
    let (key, value) = s
        .split_once('=')
        .ok_or_else(|| AppError::usage(format!("expected KEY=VALUE, got {s:?}")))?;
    if value.is_empty() {
        return Err(AppError::usage(format!("empty value in assignment {s:?}")));
    }
    let epc = parse_epc_arg(key)?;
    Ok((epc, value.to_string()))
}

pub fn parse_raw_prop(s: &str) -> AppResult<(u8, Vec<u8>)> {
    match s.split_once('=') {
        Some((key, value)) => {
            let epc = parse_epc_arg(key)?;
            let edt = codec::parse_hex(value).map_err(AppError::usage)?;
            Ok((epc, edt))
        }
        None => {
            let epc = parse_epc_arg(s)?;
            Ok((epc, Vec::new()))
        }
    }
}

/// Parse `"a.b.c.d/prefix"` into the masked network address (as `u32`) and
/// the prefix length. Only this exact form is accepted; a prefix below /20
/// is rejected as a usage error with no override (the sweep guard).
pub fn parse_cidr(s: &str) -> AppResult<(u32, u8)> {
    let usage = |detail: String| AppError::usage(detail);
    let trimmed = s.trim();
    let (ip_part, prefix_part) = trimmed
        .split_once('/')
        .ok_or_else(|| usage(format!("invalid CIDR {s:?}: expected a.b.c.d/prefix")))?;
    if ip_part.is_empty() || prefix_part.is_empty() {
        return Err(usage(format!(
            "invalid CIDR {s:?}: expected a.b.c.d/prefix"
        )));
    }
    let ip: Ipv4Addr = ip_part
        .parse()
        .map_err(|_| usage(format!("invalid CIDR address in {s:?}")))?;
    let prefix: u8 = prefix_part
        .parse()
        .map_err(|_| usage(format!("invalid CIDR prefix in {s:?}")))?;
    if prefix > 32 {
        return Err(usage(format!(
            "invalid CIDR prefix /{prefix} in {s:?}: must be at most /32"
        )));
    }
    if prefix < 20 {
        return Err(usage(format!(
            "CIDR prefix /{prefix} is too broad: minimum is /20"
        )));
    }
    let mask = u32::MAX << (32 - u32::from(prefix));
    Ok((u32::from(ip) & mask, prefix))
}

/// Lazy host iterator over a CIDR range: network and broadcast addresses are
/// excluded (except for /31 and /32, where those addresses are the only
/// ones in range and are included), addresses are yielded in ascending
/// `u32` order, and nothing is materialized up front.
struct HostIter {
    next: u64,
    end_exclusive: u64,
}

impl Iterator for HostIter {
    type Item = Ipv4Addr;

    fn next(&mut self) -> Option<Self::Item> {
        if self.next < self.end_exclusive {
            let value = self.next as u32;
            self.next += 1;
            Some(Ipv4Addr::from(value))
        } else {
            None
        }
    }
}

fn host_iter(network: u32, prefix: u8) -> HostIter {
    let broadcast = match prefix {
        0 => u32::MAX,
        32 => network,
        p => network | ((1u32 << (32 - u32::from(p))) - 1),
    };
    // /31 has only the network and broadcast addresses and /32 only its
    // single address: include both boundary addresses for those prefixes.
    // For every other prefix the network/broadcast addresses stay excluded.
    let (next, end_exclusive) = match prefix {
        31 | 32 => (u64::from(network), u64::from(broadcast) + 1),
        _ => (u64::from(network.saturating_add(1)), u64::from(broadcast)),
    };
    HostIter {
        next,
        end_exclusive,
    }
}

// ---------------------------------------------------------------------------
// Shared transact plumbing
// ---------------------------------------------------------------------------

struct Received {
    frame: Frame,
    src: Ipv4Addr,
    raw: Vec<u8>,
}

fn request_frame(eoj: Eoj, esv: Esv, props: Vec<Property>) -> Frame {
    Frame::standard(generate_tid(), CONTROLLER_EOJ, eoj, esv, props)
}

fn empty_props(epcs: &[u8]) -> Vec<Property> {
    epcs.iter()
        .map(|&epc| Property {
            epc,
            edt: Vec::new(),
        })
        .collect()
}

/// Upper bound for --timeout-ms (24 h). Instant overflow behaviour differs
/// by platform, so the cap is enforced explicitly instead of relying on
/// checked_add alone.
const MAX_TIMEOUT_MS: u64 = 86_400_000;

/// The collection deadline for one-shot commands. An excessive timeout
/// is a usage error detected before anything is sent.
fn deadline_with(opts: &CommonOpts) -> AppResult<Instant> {
    if opts.timeout_ms > MAX_TIMEOUT_MS {
        return Err(AppError::usage("timeout-ms is too large"));
    }
    Instant::now()
        .checked_add(opts.timeout())
        .ok_or_else(|| AppError::usage("timeout-ms is too large"))
}

fn timeout_error(target: Ipv4Addr, opts: &CommonOpts) -> AppError {
    AppError::timeout(format!(
        "no response from {target} within {:?}",
        opts.timeout()
    ))
}

/// Reject property lists the wire format cannot represent: OPC and PDC are
/// single bytes, so more than 255 properties or an EDT longer than 255
/// bytes would be silently truncated by `Frame::build`. Checked before
/// any send on every path.
fn validate_props(props: &[Property]) -> AppResult<()> {
    if props.len() > 255 {
        return Err(AppError::usage(format!(
            "too many properties: {} (max 255)",
            props.len()
        )));
    }
    for prop in props {
        if prop.edt.len() > 255 {
            return Err(AppError::usage(format!(
                "EDT for EPC {} is too long: {} bytes (max 255)",
                codec::format_epc(prop.epc),
                prop.edt.len()
            )));
        }
    }
    Ok(())
}

/// Send `request` and collect the first adopted response.
///
/// Adoption: source address equals `target`, standard format, TID matches
/// the request, and the ESV is a response or an SNA. Unparseable and
/// non-matching packets are discarded and the wait continues until the
/// deadline; `recv` returning `None` before an adoption is a timeout.
fn transact<T: UdpTransport>(
    t: &mut T,
    target: Ipv4Addr,
    request: &Frame,
    opts: &CommonOpts,
) -> AppResult<Received> {
    let tid = request.tid();
    let deadline = deadline_with(opts)?;
    t.send_to(target, ECHONET_PORT, &request.build())?;
    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .unwrap_or(Duration::ZERO);
        if remaining.is_zero() {
            return Err(timeout_error(target, opts));
        }
        match t.recv(remaining)? {
            None => {
                return Err(timeout_error(target, opts));
            }
            Some((src, _port, bytes)) => {
                let Ok(frame) = Frame::parse(&bytes) else {
                    continue;
                };
                if src != target || !frame.is_standard_format() || frame.tid() != tid {
                    continue;
                }
                if !frame
                    .esv()
                    .is_some_and(|esv| esv.is_response() || esv.is_sna())
                {
                    continue;
                }
                return Ok(Received {
                    frame,
                    src,
                    raw: bytes,
                });
            }
        }
    }
}

/// EPC-by-EPC SNA outcome as the `device_rejected` error context:
/// `[{"epc": "80", "accepted": bool, "edt_hex": ".."}, ...]` where accepted
/// means the device echoed a value (non-empty EDT) for that EPC.
fn sna_error(frame: &Frame) -> AppError {
    let context = serde_json::Value::Array(
        frame
            .properties()
            .iter()
            .map(|prop| {
                serde_json::json!({
                    "epc": codec::format_epc(prop.epc),
                    "accepted": !prop.edt.is_empty(),
                    "edt_hex": codec::to_hex(&prop.edt),
                })
            })
            .collect(),
    );
    AppError::device_rejected("device rejected the request (SNA)").with_context(context)
}

fn ensure_not_sna(frame: &Frame) -> AppResult<()> {
    if frame.esv().is_some_and(|esv| esv.is_sna()) {
        Err(sna_error(frame))
    } else {
        Ok(())
    }
}

fn response_esv(frame: &Frame) -> String {
    frame.esv().map(codec::format_esv).unwrap_or_default()
}

fn decoded_props(frame: &Frame) -> Vec<PropertyOutput> {
    frame
        .properties()
        .iter()
        .map(|prop| {
            PropertyOutput::new(prop.epc, &prop.edt, spec::decode_value(prop.epc, &prop.edt))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// get
// ---------------------------------------------------------------------------

pub fn get<T: UdpTransport>(
    t: &mut T,
    ip: Ipv4Addr,
    eoj: Eoj,
    epcs: &[u8],
    opts: &CommonOpts,
) -> AppResult<GetOutput> {
    let props = empty_props(epcs);
    validate_props(&props)?;
    let request = request_frame(eoj, Esv::GET, props);
    let received = transact(t, ip, &request, opts)?;
    ensure_not_sna(&received.frame)?;
    Ok(GetOutput {
        ip: ip.to_string(),
        eoj: codec::format_eoj(eoj),
        esv: response_esv(&received.frame),
        properties: decoded_props(&received.frame),
    })
}

// ---------------------------------------------------------------------------
// set
// ---------------------------------------------------------------------------

/// Encode one `set` value. Priority: (1) a `0x` prefix is always raw hex,
/// even for dictionary-known EPCs; (2) a dictionary-known non-rar EPC goes
/// through `spec::encode_value`; (3) everything else (unknown EPCs and
/// raw-typed known EPCs) is parsed as raw hex.
fn encode_assignment_value(epc: u8, value: &str) -> AppResult<Vec<u8>> {
    let edt = if value.starts_with("0x") || value.starts_with("0X") {
        codec::parse_hex(value).map_err(AppError::usage)?
    } else if let Some(entry) = spec::lookup(epc) {
        if matches!(entry.value_type, ValueType::Raw) {
            codec::parse_hex(value).map_err(AppError::usage)?
        } else {
            spec::encode_value(epc, value).map_err(AppError::usage)?
        }
    } else {
        codec::parse_hex(value).map_err(AppError::usage)?
    };
    // An empty EDT (e.g. `80=0x`) would silently become PDC=0 on the wire;
    // reject it on every branch instead of sending a hollow property.
    if edt.is_empty() {
        return Err(AppError::usage(format!(
            "empty value for EPC {}",
            codec::format_epc(epc)
        )));
    }
    Ok(edt)
}

pub fn set<T: UdpTransport>(
    t: &mut T,
    ip: Ipv4Addr,
    eoj: Eoj,
    assignments: &[(u8, String)],
    nowait: bool,
    opts: &CommonOpts,
) -> AppResult<SetOutput> {
    // Validate and encode everything before sending anything.
    let mut props: Vec<Property> = Vec::with_capacity(assignments.len());
    for (epc, value) in assignments {
        let edt = encode_assignment_value(*epc, value)?;
        props.push(Property { epc: *epc, edt });
    }
    validate_props(&props)?;

    if nowait {
        let request = request_frame(eoj, Esv::SET_I, props);
        t.send_to(ip, ECHONET_PORT, &request.build())?;
        let properties = request
            .properties()
            .iter()
            .map(|prop| PropertyOutput::new(prop.epc, &prop.edt, None))
            .collect();
        return Ok(SetOutput {
            ip: ip.to_string(),
            eoj: codec::format_eoj(eoj),
            esv: codec::format_esv(Esv::SET_I),
            properties,
        });
    }

    let request = request_frame(eoj, Esv::SET_C, props);
    let received = transact(t, ip, &request, opts)?;
    ensure_not_sna(&received.frame)?;
    Ok(SetOutput {
        ip: ip.to_string(),
        eoj: codec::format_eoj(eoj),
        esv: response_esv(&received.frame),
        properties: decoded_props(&received.frame),
    })
}

// ---------------------------------------------------------------------------
// describe
// ---------------------------------------------------------------------------

fn prop_infos(frame: &Frame, epc: u8) -> AppResult<Vec<PropInfo>> {
    // A property missing from the response is an empty map; a present but
    // malformed map EDT is a usage error.
    let epcs = match frame.properties().iter().find(|prop| prop.epc == epc) {
        None => Vec::new(),
        Some(prop) => spec::parse_property_map(&prop.edt).map_err(AppError::usage)?,
    };
    Ok(epcs
        .iter()
        .map(|&epc| match spec::lookup(epc) {
            Some(entry) => PropInfo::from_spec(entry),
            None => PropInfo {
                epc: codec::format_epc(epc),
                name: None,
                value_type: None,
                allowed: None,
            },
        })
        .collect())
}

pub fn describe<T: UdpTransport>(
    t: &mut T,
    ip: Ipv4Addr,
    eoj: Eoj,
    opts: &CommonOpts,
) -> AppResult<DescribeOutput> {
    let props = empty_props(&[0x9D, 0x9E, 0x9F]);
    validate_props(&props)?;
    let request = request_frame(eoj, Esv::GET, props);
    let received = transact(t, ip, &request, opts)?;
    ensure_not_sna(&received.frame)?;
    Ok(DescribeOutput {
        ip: ip.to_string(),
        eoj: codec::format_eoj(eoj),
        announce: prop_infos(&received.frame, 0x9D)?,
        settable: prop_infos(&received.frame, 0x9E)?,
        gettable: prop_infos(&received.frame, 0x9F)?,
    })
}

// ---------------------------------------------------------------------------
// raw
// ---------------------------------------------------------------------------

pub fn raw<T: UdpTransport>(
    t: &mut T,
    ip: Ipv4Addr,
    eoj: Eoj,
    esv: Esv,
    props: &[(u8, Vec<u8>)],
    nowait: bool,
    opts: &CommonOpts,
) -> AppResult<RawOutput> {
    let prop_list: Vec<Property> = props
        .iter()
        .map(|(epc, edt)| Property {
            epc: *epc,
            edt: edt.clone(),
        })
        .collect();
    validate_props(&prop_list)?;
    let request = Frame::standard(generate_tid(), CONTROLLER_EOJ, eoj, esv, prop_list);
    if nowait {
        let bytes = request.build();
        t.send_to(ip, ECHONET_PORT, &bytes)?;
        return Ok(RawOutput::new(
            FrameOutput::from_frame(&request, None),
            &bytes,
        ));
    }
    // Adoption requires a response or SNA ESV (as everywhere else), but an
    // SNA is returned as a normal RawOutput rather than an error.
    let received = transact(t, ip, &request, opts)?;
    Ok(RawOutput::new(
        FrameOutput::from_frame(&received.frame, Some(received.src)),
        &received.raw,
    ))
}

// ---------------------------------------------------------------------------
// discover
// ---------------------------------------------------------------------------

/// Parse an instance-list EDT (0xD5): count byte followed by count EOJs.
/// Returns `None` when the length does not match the count.
fn parse_instance_list(edt: &[u8]) -> Option<Vec<Eoj>> {
    let (&count, rest) = edt.split_first()?;
    if rest.len() != usize::from(count) * 3 {
        return None;
    }
    let mut instances = Vec::with_capacity(usize::from(count));
    let mut offset = 0;
    while offset < rest.len() {
        let (Some(&b0), Some(&b1), Some(&b2)) =
            (rest.get(offset), rest.get(offset + 1), rest.get(offset + 2))
        else {
            return None;
        };
        instances.push([b0, b1, b2]);
        offset += 3;
    }
    Some(instances)
}

pub fn discover<T: UdpTransport>(
    t: &mut T,
    cidr: Option<&str>,
    opts: &CommonOpts,
) -> AppResult<DiscoverOutput> {
    // The CIDR guard runs before anything is sent.
    let sweep = match cidr {
        Some(s) => Some(parse_cidr(s)?),
        None => None,
    };

    let tid = generate_tid();
    let request = Frame::standard(
        tid,
        CONTROLLER_EOJ,
        NODE_PROFILE_EOJ,
        Esv::INF_REQ,
        vec![Property {
            epc: 0xD5,
            edt: Vec::new(),
        }],
    );
    let bytes = request.build();
    // Validate the timeout before sending anything; the collection
    // deadline itself starts only after every send below has completed,
    // so a CIDR sweep does not eat into the collection window.
    let _ = deadline_with(opts)?;

    t.send_to(MULTICAST_ADDR, ECHONET_PORT, &bytes)?;
    if let Some((network, prefix)) = sweep {
        for host in host_iter(network, prefix) {
            t.send_to(host, ECHONET_PORT, &bytes)?;
        }
    }
    let deadline = deadline_with(opts)?;

    let mut nodes: Vec<DiscoverNode> = Vec::new();
    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .unwrap_or(Duration::ZERO);
        if remaining.is_zero() {
            break;
        }
        match t.recv(remaining)? {
            None => break,
            Some((src, _port, raw)) => {
                let Ok(frame) = Frame::parse(&raw) else {
                    continue;
                };
                if !frame.is_standard_format()
                    || frame.tid() != Some(tid)
                    || !frame
                        .esv()
                        .is_some_and(|esv| esv.is_response() || esv.is_sna())
                {
                    continue;
                }
                let props = frame.properties();
                let Some(prop) = props.iter().find(|p| p.epc == 0xD5) else {
                    continue;
                };
                let Some(instances) = parse_instance_list(&prop.edt) else {
                    continue;
                };
                let ip_string = src.to_string();
                let node_index = match nodes.iter().position(|n| n.ip == ip_string) {
                    Some(index) => index,
                    None => {
                        nodes.push(DiscoverNode {
                            ip: ip_string,
                            instances: Vec::new(),
                        });
                        nodes.len() - 1
                    }
                };
                let Some(node) = nodes.get_mut(node_index) else {
                    continue;
                };
                for instance in instances {
                    let formatted = codec::format_eoj(instance);
                    if !node.instances.contains(&formatted) {
                        node.instances.push(formatted);
                    }
                }
            }
        }
    }
    Ok(DiscoverOutput { nodes })
}

// ---------------------------------------------------------------------------
// listen
// ---------------------------------------------------------------------------

pub fn listen<T: UdpTransport>(
    t: &mut T,
    stop: &AtomicBool,
    emit: &mut dyn FnMut(FrameOutput),
) -> AppResult<()> {
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        match t.recv(Duration::from_millis(200))? {
            None => {
                if t.is_done() {
                    break;
                }
            }
            Some((src, _port, bytes)) => {
                let Ok(frame) = Frame::parse(&bytes) else {
                    continue;
                };
                if !frame.is_standard_format() {
                    continue;
                }
                if frame.esv() == Some(Esv::INFC) {
                    if let (Some(tid), Some(seoj), Some(deoj)) =
                        (frame.tid(), frame.seoj(), frame.deoj())
                    {
                        let props: Vec<Property> = frame
                            .properties()
                            .iter()
                            .map(|prop| Property {
                                epc: prop.epc,
                                edt: Vec::new(),
                            })
                            .collect();
                        let response = Frame::standard(tid, deoj, seoj, Esv::INFC_RES, props);
                        t.send_to(src, ECHONET_PORT, &response.build())?;
                    }
                }
                emit(FrameOutput::from_frame(&frame, Some(src)));
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// tests (MockTransport only; no real socket, no sleeping on deadlines —
// the mock returns queued packets and `None` immediately)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::Property;
    use crate::error::ErrKind;
    use crate::output::FrameOutput;
    use crate::transport::MockTransport;
    use serde_json::json;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    fn ip() -> Ipv4Addr {
        Ipv4Addr::new(192, 0, 2, 1)
    }

    fn device_eoj() -> Eoj {
        [0x01, 0x30, 0x01]
    }

    fn prop(epc: u8, edt: &[u8]) -> Property {
        Property {
            epc,
            edt: edt.to_vec(),
        }
    }

    fn response_frame(tid: u16, esv: Esv, props: Vec<Property>) -> Frame {
        Frame::standard(tid, device_eoj(), CONTROLLER_EOJ, esv, props)
    }

    /// Queue one copy of `template` for every possible TID (patched into
    /// bytes 2..4). The generated request TID is therefore matched exactly
    /// once, and every earlier copy doubles as a wrong-TID discard case.
    /// This keeps the tests independent of `generate_tid()`'s output.
    fn queue_any_tid(mock: &mut MockTransport, src: Ipv4Addr, template: &Frame) {
        let mut bytes = template.build();
        for tid in 0u32..=0xFFFF {
            bytes[2] = (tid >> 8) as u8;
            bytes[3] = tid as u8;
            mock.push_recv(src, ECHONET_PORT, bytes.clone());
        }
    }

    fn sent_frame(mock: &MockTransport, index: usize) -> Frame {
        Frame::parse(&mock.sent_packets()[index].2).expect("sent packet should be a frame")
    }

    fn instance_list_edt(instances: &[Eoj]) -> Vec<u8> {
        let mut edt = vec![instances.len() as u8];
        for instance in instances {
            edt.extend_from_slice(instance);
        }
        edt
    }

    /// Form-2 property-map EDT (see `spec::parse_property_map`): with
    /// `offset = epc - 0x80`, byte `offset % 16` carries bit `offset / 16`
    /// (e.g. 0x80 = byte 0/bit 0, 0x9D = byte 13/bit 1).
    fn bitmap_map_edt(epcs: &[u8]) -> Vec<u8> {
        let mut bitmap = [0u8; 16];
        for &epc in epcs {
            let offset = usize::from(epc - 0x80);
            bitmap[offset % 16] |= 1u8 << (offset / 16);
        }
        let mut edt = vec![16u8];
        edt.extend_from_slice(&bitmap);
        edt
    }

    // -- parse helpers ------------------------------------------------------

    #[test]
    fn common_opts_default_timeout_is_2000ms() {
        let opts = CommonOpts::default();
        assert_eq!(opts.timeout_ms, 2000);
        assert_eq!(opts.timeout(), Duration::from_millis(2000));
        assert_eq!(opts.interface, None);
    }

    #[test]
    fn parse_arg_helpers() {
        assert_eq!(parse_eoj_arg("013001"), Ok(device_eoj()));
        assert_eq!(parse_eoj_arg("0X05FF01"), Ok(CONTROLLER_EOJ));
        assert_eq!(parse_eoj_arg("01301").unwrap_err().kind(), ErrKind::Usage);
        assert_eq!(parse_epc_arg("80"), Ok(0x80));
        assert_eq!(parse_epc_arg("0x9D"), Ok(0x9D));
        assert!(parse_epc_arg("8").is_err());

        assert_eq!(parse_assignment("80=on"), Ok((0x80, "on".to_string())));
        assert_eq!(parse_assignment("80").unwrap_err().kind(), ErrKind::Usage);
        assert!(parse_assignment("80=").is_err());
        assert!(parse_assignment("=30").is_err());
        assert!(parse_assignment("GG=30").is_err());

        assert_eq!(parse_raw_prop("80"), Ok((0x80, Vec::new())));
        assert_eq!(parse_raw_prop("80=30ff"), Ok((0x80, vec![0x30, 0xFF])));
        assert_eq!(parse_raw_prop("80=0x30"), Ok((0x80, vec![0x30])));
        assert!(parse_raw_prop("80=zz").is_err());
        assert!(parse_raw_prop("8=30").is_err());
    }

    #[test]
    fn parse_cidr_cases() {
        // Host bits are masked down to the network address.
        assert_eq!(
            parse_cidr("192.168.3.4/20"),
            Ok((u32::from(Ipv4Addr::new(192, 168, 0, 0)), 20))
        );
        assert_eq!(
            parse_cidr("10.0.0.0/32"),
            Ok((u32::from(Ipv4Addr::new(10, 0, 0, 0)), 32))
        );
        // /19 (and anything broader) is refused, as are malformed forms.
        assert_eq!(
            parse_cidr("192.168.0.0/19").unwrap_err().kind(),
            ErrKind::Usage
        );
        assert!(parse_cidr("192.168.0.0").is_err());
        assert!(parse_cidr("192.168.0.0/").is_err());
        assert!(parse_cidr("192.168.0.0/33").is_err());
        assert!(parse_cidr("192.168.0.0/-1").is_err());
        assert!(parse_cidr("192.168.0.0/20/1").is_err());
        assert!(parse_cidr("999.168.0.0/20").is_err());
        assert!(parse_cidr("/20").is_err());
        assert!(parse_cidr("").is_err());
    }

    // -- get ----------------------------------------------------------------

    #[test]
    fn get_success_and_sent_contents() {
        let mut mock = MockTransport::new();
        queue_any_tid(
            &mut mock,
            ip(),
            &response_frame(0, Esv::GET_RES, vec![prop(0x80, &[0x30])]),
        );
        let out = get(
            &mut mock,
            ip(),
            device_eoj(),
            &[0x80],
            &CommonOpts::default(),
        )
        .expect("get should succeed");
        assert_eq!(out.ip, "192.0.2.1");
        assert_eq!(out.eoj, "013001");
        assert_eq!(out.esv, "72");
        assert_eq!(out.properties.len(), 1);
        assert_eq!(out.properties[0].epc, "80");
        assert_eq!(out.properties[0].edt_hex, "30");
        assert_eq!(out.properties[0].value, Some(json!("on")));

        assert_eq!(mock.sent_packets().len(), 1);
        let (dest, port, _) = &mock.sent_packets()[0];
        assert_eq!(*dest, ip());
        assert_eq!(*port, ECHONET_PORT);
        let sent = sent_frame(&mock, 0);
        assert_eq!(sent.seoj(), Some(CONTROLLER_EOJ));
        assert_eq!(sent.deoj(), Some(device_eoj()));
        assert_eq!(sent.esv(), Some(Esv::GET));
        assert!(sent.tid().is_some());
        assert_ne!(sent.tid(), Some(0));
        assert_eq!(sent.properties(), vec![prop(0x80, &[])]);
    }

    #[test]
    fn get_timeout_is_timeout_error() {
        let mut mock = MockTransport::new();
        let err = get(
            &mut mock,
            ip(),
            device_eoj(),
            &[0x80],
            &CommonOpts::default(),
        )
        .expect_err("empty mock should time out");
        assert_eq!(err.kind(), ErrKind::Timeout);
        assert_eq!(err.exit_code(), 3);
        assert_eq!(mock.sent_packets().len(), 1);
    }

    #[test]
    fn get_zero_timeout_times_out_without_recv() {
        // The deadline is already expired: the queued packet must not be
        // consumed by a recv(0) fall-through.
        let mut mock = MockTransport::new();
        mock.queue_frame(
            ip(),
            &response_frame(0x1234, Esv::GET_RES, vec![prop(0x80, &[0x30])]),
        );
        let opts = CommonOpts {
            timeout_ms: 0,
            interface: None,
        };
        let err = get(&mut mock, ip(), device_eoj(), &[0x80], &opts)
            .expect_err("zero timeout should time out");
        assert_eq!(err.kind(), ErrKind::Timeout);
        assert_eq!(mock.pending(), 1);
    }

    #[test]
    fn huge_timeout_is_usage_and_sends_nothing() {
        let opts = CommonOpts {
            timeout_ms: u64::MAX,
            interface: None,
        };
        let mut mock = MockTransport::new();
        let err = get(&mut mock, ip(), device_eoj(), &[0x80], &opts)
            .expect_err("overflowing timeout should be a usage error");
        assert_eq!(err.kind(), ErrKind::Usage);
        assert!(mock.sent_packets().is_empty());

        let mut mock = MockTransport::new();
        let err = discover(&mut mock, None, &opts)
            .expect_err("overflowing timeout should be a usage error");
        assert_eq!(err.kind(), ErrKind::Usage);
        assert!(mock.sent_packets().is_empty());
    }

    #[test]
    fn get_too_many_properties_is_usage_and_sends_nothing() {
        let mut mock = MockTransport::new();
        let epcs = vec![0x80u8; 256];
        let err = get(&mut mock, ip(), device_eoj(), &epcs, &CommonOpts::default())
            .expect_err("256 properties exceed the one-byte OPC");
        assert_eq!(err.kind(), ErrKind::Usage);
        assert!(mock.sent_packets().is_empty());
    }

    #[test]
    fn get_sna_is_device_rejected_with_context() {
        let mut mock = MockTransport::new();
        queue_any_tid(
            &mut mock,
            ip(),
            &response_frame(0, Esv::GET_SNA, vec![prop(0x80, &[0x30]), prop(0x81, &[])]),
        );
        let err = get(
            &mut mock,
            ip(),
            device_eoj(),
            &[0x80, 0x81],
            &CommonOpts::default(),
        )
        .expect_err("SNA should be device_rejected");
        assert_eq!(err.kind(), ErrKind::DeviceRejected);
        assert_eq!(err.exit_code(), 4);
        // 0x80 carries a value (accepted), 0x81 has PDC=0 (not accepted).
        assert_eq!(
            err.context(),
            Some(&json!([
                {"epc": "80", "accepted": true, "edt_hex": "30"},
                {"epc": "81", "accepted": false, "edt_hex": ""},
            ]))
        );
    }

    #[test]
    fn get_discards_wrong_src_then_accepts() {
        // The wrong-src frame is discarded on the address check alone; the
        // any-TID series behind it additionally discards every wrong TID
        // until the matching one.
        let mut mock = MockTransport::new();
        mock.queue_frame(
            Ipv4Addr::new(192, 0, 2, 99),
            &response_frame(0x9999, Esv::GET_RES, vec![prop(0x80, &[0x31])]),
        );
        queue_any_tid(
            &mut mock,
            ip(),
            &response_frame(0, Esv::GET_RES, vec![prop(0x80, &[0x30])]),
        );
        let out = get(
            &mut mock,
            ip(),
            device_eoj(),
            &[0x80],
            &CommonOpts::default(),
        )
        .expect("get should succeed after discarding the wrong-src frame");
        assert_eq!(out.properties[0].value, Some(json!("on")));
    }

    // -- set ----------------------------------------------------------------

    #[test]
    fn set_hex_prefix_wins_over_dictionary() {
        // "0x30ff" as an enum encode would be out of range; the raw-hex
        // branch must win because of the 0x prefix.
        let mut mock = MockTransport::new();
        let out = set(
            &mut mock,
            ip(),
            device_eoj(),
            &[(0x80, "0x30ff".to_string())],
            true,
            &CommonOpts::default(),
        )
        .expect("0x-prefixed set should succeed");
        assert_eq!(out.esv, "60");
        assert_eq!(out.properties[0].edt_hex, "30ff");
        assert_eq!(
            sent_frame(&mock, 0).properties(),
            vec![prop(0x80, &[0x30, 0xFF])]
        );
    }

    #[test]
    fn set_known_epc_uses_dictionary() {
        let mut mock = MockTransport::new();
        let out = set(
            &mut mock,
            ip(),
            device_eoj(),
            &[
                (0x80, "on".to_string()),
                (0xA0, "cool".to_string()),
                (0xA3, "25".to_string()),
            ],
            true,
            &CommonOpts::default(),
        )
        .expect("dictionary set should succeed");
        assert_eq!(
            sent_frame(&mock, 0).properties(),
            vec![prop(0x80, &[0x30]), prop(0xA0, &[0x42]), prop(0xA3, &[25]),]
        );
        assert_eq!(out.properties[1].edt_hex, "42");
    }

    #[test]
    fn set_unknown_and_raw_epcs_use_raw_hex() {
        let mut mock = MockTransport::new();
        set(
            &mut mock,
            ip(),
            device_eoj(),
            &[
                (0xC1, "30".to_string()),   // unknown EPC
                (0x81, "1234".to_string()), // known Raw-typed EPC
            ],
            true,
            &CommonOpts::default(),
        )
        .expect("raw-hex set should succeed");
        assert_eq!(
            sent_frame(&mock, 0).properties(),
            vec![prop(0xC1, &[0x30]), prop(0x81, &[0x12, 0x34])]
        );
    }

    #[test]
    fn set_invalid_value_sends_nothing() {
        let mut mock = MockTransport::new();
        // The second assignment is out of range for a U8: validation of all
        // assignments happens before any send.
        let err = set(
            &mut mock,
            ip(),
            device_eoj(),
            &[(0x80, "on".to_string()), (0xA3, "999".to_string())],
            true,
            &CommonOpts::default(),
        )
        .expect_err("invalid value should be a usage error");
        assert_eq!(err.kind(), ErrKind::Usage);
        assert_eq!(err.exit_code(), 1);
        assert!(mock.sent_packets().is_empty());

        let mut mock = MockTransport::new();
        let err = set(
            &mut mock,
            ip(),
            device_eoj(),
            &[(0x80, "banana".to_string())],
            false,
            &CommonOpts::default(),
        )
        .expect_err("non-numeric enum value should be a usage error");
        assert_eq!(err.kind(), ErrKind::Usage);
        assert!(mock.sent_packets().is_empty());
    }

    #[test]
    fn set_empty_encoded_value_is_usage_and_sends_nothing() {
        // Every encoding branch must reject an empty EDT (`80=0x`, an
        // unknown EPC given `0x`, and a direct empty value alike).
        let cases: Vec<Vec<(u8, String)>> = vec![
            vec![(0x80, "0x".to_string())],
            vec![(0xC1, "0x".to_string())],
            vec![(0xC1, String::new())],
        ];
        for assignments in cases {
            let mut mock = MockTransport::new();
            let err = set(
                &mut mock,
                ip(),
                device_eoj(),
                &assignments,
                true,
                &CommonOpts::default(),
            )
            .expect_err("empty encoded EDT should be a usage error");
            assert_eq!(err.kind(), ErrKind::Usage);
            assert!(mock.sent_packets().is_empty());
        }
    }

    #[test]
    fn set_oversized_edt_is_usage_and_sends_nothing() {
        let mut mock = MockTransport::new();
        let err = set(
            &mut mock,
            ip(),
            device_eoj(),
            &[(0xC1, "aa".repeat(256))],
            true,
            &CommonOpts::default(),
        )
        .expect_err("a 256-byte EDT exceeds the one-byte PDC");
        assert_eq!(err.kind(), ErrKind::Usage);
        assert!(mock.sent_packets().is_empty());
    }

    #[test]
    fn set_nowait_sends_set_i_and_returns_encoded_props() {
        let mut mock = MockTransport::new();
        let out = set(
            &mut mock,
            ip(),
            device_eoj(),
            &[(0x80, "off".to_string())],
            true,
            &CommonOpts::default(),
        )
        .expect("nowait set should succeed with no response queued");
        assert_eq!(out.esv, "60");
        assert_eq!(out.properties.len(), 1);
        assert_eq!(out.properties[0].epc, "80");
        assert_eq!(out.properties[0].edt_hex, "31");
        // Encoded EDT is echoed, but without a decoded value.
        assert_eq!(out.properties[0].value, None);
        let sent = sent_frame(&mock, 0);
        assert_eq!(sent.esv(), Some(Esv::SET_I));
        assert_eq!(sent.seoj(), Some(CONTROLLER_EOJ));
        assert_eq!(mock.sent_packets()[0].1, ECHONET_PORT);
    }

    #[test]
    fn set_wait_uses_set_c_and_decodes_response() {
        let mut mock = MockTransport::new();
        queue_any_tid(
            &mut mock,
            ip(),
            &response_frame(0, Esv::SET_RES, vec![prop(0x80, &[0x30])]),
        );
        let out = set(
            &mut mock,
            ip(),
            device_eoj(),
            &[(0x80, "on".to_string())],
            false,
            &CommonOpts::default(),
        )
        .expect("set should succeed");
        assert_eq!(out.esv, "71");
        assert_eq!(out.properties[0].value, Some(json!("on")));
        assert_eq!(sent_frame(&mock, 0).esv(), Some(Esv::SET_C));
    }

    // -- discover -----------------------------------------------------------

    #[test]
    fn discover_merges_instances_per_src_and_skips_bad_edt() {
        let src1 = Ipv4Addr::new(192, 0, 2, 10);
        let src2 = Ipv4Addr::new(192, 0, 2, 20);
        let mut mock = MockTransport::new();
        // src1: two instances.
        queue_any_tid(
            &mut mock,
            src1,
            &response_frame(
                0,
                Esv::INF,
                vec![prop(
                    0xD5,
                    &instance_list_edt(&[[0x01, 0x30, 0x01], [0x01, 0x30, 0x02]]),
                )],
            ),
        );
        // src2 with a malformed instance list (count 2 but only 1 byte):
        // the matching-TID copy must be discarded, not fail the command.
        queue_any_tid(
            &mut mock,
            src2,
            &response_frame(0, Esv::INF, vec![prop(0xD5, &[2, 0x01])]),
        );
        // src2 valid.
        queue_any_tid(
            &mut mock,
            src2,
            &response_frame(
                0,
                Esv::INF,
                vec![prop(0xD5, &instance_list_edt(&[[0x02, 0x40, 0x01]]))],
            ),
        );
        // src1 again: one duplicate and one new instance (de-duplicated,
        // order preserved).
        queue_any_tid(
            &mut mock,
            src1,
            &response_frame(
                0,
                Esv::INF,
                vec![prop(
                    0xD5,
                    &instance_list_edt(&[[0x01, 0x30, 0x02], [0x01, 0x30, 0x03]]),
                )],
            ),
        );

        let out =
            discover(&mut mock, None, &CommonOpts::default()).expect("discover should succeed");
        assert_eq!(out.nodes.len(), 2);
        assert_eq!(out.nodes[0].ip, "192.0.2.10");
        assert_eq!(out.nodes[0].instances, vec!["013001", "013002", "013003"]);
        assert_eq!(out.nodes[1].ip, "192.0.2.20");
        assert_eq!(out.nodes[1].instances, vec!["024001"]);

        assert_eq!(mock.sent_packets().len(), 1);
        assert_eq!(mock.sent_packets()[0].0, MULTICAST_ADDR);
        assert_eq!(mock.sent_packets()[0].1, ECHONET_PORT);
        let sent = sent_frame(&mock, 0);
        assert_eq!(sent.seoj(), Some(CONTROLLER_EOJ));
        assert_eq!(sent.deoj(), Some(NODE_PROFILE_EOJ));
        assert_eq!(sent.esv(), Some(Esv::INF_REQ));
        assert_eq!(sent.properties(), vec![prop(0xD5, &[])]);
    }

    #[test]
    fn discover_zero_responses_is_ok_empty() {
        let mut mock = MockTransport::new();
        let out = discover(&mut mock, None, &CommonOpts::default())
            .expect("discover with no responses should be Ok");
        assert!(out.nodes.is_empty());
        assert_eq!(mock.sent_packets().len(), 1);
        assert_eq!(mock.sent_packets()[0].0, MULTICAST_ADDR);
    }

    #[test]
    fn discover_cidr_broader_than_slash20_is_refused_without_sending() {
        let mut mock = MockTransport::new();
        let err = discover(&mut mock, Some("192.168.0.0/19"), &CommonOpts::default())
            .expect_err("/19 should be refused");
        assert_eq!(err.kind(), ErrKind::Usage);
        assert_eq!(err.exit_code(), 1);
        assert!(mock.sent_packets().is_empty());
    }

    #[test]
    fn discover_cidr_slash20_sweeps_all_hosts_lazily() {
        let mut mock = MockTransport::new();
        let out = discover(&mut mock, Some("192.168.0.0/20"), &CommonOpts::default())
            .expect("discover /20 should succeed");
        assert!(out.nodes.is_empty());
        // 1 multicast + 4094 unicast hosts (network/broadcast excluded).
        assert_eq!(mock.sent_packets().len(), 4095);
        assert_eq!(mock.sent_packets()[0].0, MULTICAST_ADDR);
        assert_eq!(mock.sent_packets()[1].0, Ipv4Addr::new(192, 168, 0, 1));
        assert_eq!(
            mock.sent_packets().last().map(|p| p.0),
            Some(Ipv4Addr::new(192, 168, 15, 254))
        );
        let network = Ipv4Addr::new(192, 168, 0, 0);
        let broadcast = Ipv4Addr::new(192, 168, 15, 255);
        let mut previous = u32::from(network);
        for (dest, port, bytes) in &mock.sent_packets()[1..] {
            assert_eq!(*port, ECHONET_PORT);
            assert_ne!(*dest, network);
            assert_ne!(*dest, broadcast);
            assert!(u32::from(*dest) > previous);
            previous = u32::from(*dest);
            assert_eq!(*bytes, mock.sent_packets()[0].2);
        }
    }

    #[test]
    fn discover_cidr_slash31_and_slash32_include_boundary_addresses() {
        // /31: both the network and broadcast addresses are targets.
        let mut mock = MockTransport::new();
        let out = discover(&mut mock, Some("192.0.2.0/31"), &CommonOpts::default())
            .expect("discover /31 should succeed");
        assert!(out.nodes.is_empty());
        assert_eq!(mock.sent_packets().len(), 3);
        assert_eq!(mock.sent_packets()[0].0, MULTICAST_ADDR);
        assert_eq!(mock.sent_packets()[1].0, Ipv4Addr::new(192, 0, 2, 0));
        assert_eq!(mock.sent_packets()[2].0, Ipv4Addr::new(192, 0, 2, 1));

        // /32: the single address is the target.
        let mut mock = MockTransport::new();
        let out = discover(&mut mock, Some("192.0.2.1/32"), &CommonOpts::default())
            .expect("discover /32 should succeed");
        assert!(out.nodes.is_empty());
        assert_eq!(mock.sent_packets().len(), 2);
        assert_eq!(mock.sent_packets()[0].0, MULTICAST_ADDR);
        assert_eq!(mock.sent_packets()[1].0, Ipv4Addr::new(192, 0, 2, 1));
    }

    #[test]
    fn discover_discards_sna_with_empty_instance_list() {
        // An SNA is adoptable, but its 0xD5 EDT is empty (PDC=0), so the
        // instance list cannot be parsed and the response is discarded.
        let mut mock = MockTransport::new();
        queue_any_tid(
            &mut mock,
            ip(),
            &response_frame(0, Esv::INF_SNA, vec![prop(0xD5, &[])]),
        );
        let out =
            discover(&mut mock, None, &CommonOpts::default()).expect("discover should succeed");
        assert!(out.nodes.is_empty());
    }

    // -- describe -----------------------------------------------------------

    #[test]
    fn describe_handles_form1_and_form2_property_maps() {
        let mut mock = MockTransport::new();
        queue_any_tid(
            &mut mock,
            ip(),
            &response_frame(
                0,
                Esv::GET_RES,
                vec![
                    prop(0x9D, &[2, 0x80, 0xC1]),               // form 1, incl. unknown EPC
                    prop(0x9E, &bitmap_map_edt(&[0x80, 0xA0])), // form 2 bitmap
                    prop(0x9F, &[1, 0xA3]),                     // form 1
                ],
            ),
        );
        let out = describe(&mut mock, ip(), device_eoj(), &CommonOpts::default())
            .expect("describe should succeed");

        assert_eq!(out.announce.len(), 2);
        assert_eq!(out.announce[0].epc, "80");
        assert_eq!(out.announce[0].name.as_deref(), Some("operation_status"));
        assert_eq!(out.announce[0].value_type.as_deref(), Some("enum"));
        assert_eq!(out.announce[1].epc, "c1");
        assert_eq!(out.announce[1].name, None);
        assert_eq!(out.announce[1].value_type, None);
        assert_eq!(out.announce[1].allowed, None);

        let settable_epcs: Vec<&str> = out.settable.iter().map(|p| p.epc.as_str()).collect();
        assert_eq!(settable_epcs, vec!["80", "a0"]);
        assert_eq!(out.settable[1].name.as_deref(), Some("operation_mode"));

        assert_eq!(out.gettable.len(), 1);
        assert_eq!(out.gettable[0].epc, "a3");
        assert_eq!(out.gettable[0].name.as_deref(), Some("temperature_setting"));
        assert_eq!(out.gettable[0].value_type.as_deref(), Some("u8"));

        let sent = sent_frame(&mock, 0);
        assert_eq!(sent.esv(), Some(Esv::GET));
        assert_eq!(
            sent.properties(),
            vec![prop(0x9D, &[]), prop(0x9E, &[]), prop(0x9F, &[])]
        );
    }

    #[test]
    fn describe_missing_maps_are_empty() {
        let mut mock = MockTransport::new();
        queue_any_tid(
            &mut mock,
            ip(),
            &response_frame(0, Esv::GET_RES, vec![prop(0x9D, &[1, 0x80])]),
        );
        let out = describe(&mut mock, ip(), device_eoj(), &CommonOpts::default())
            .expect("describe with missing maps should succeed");
        assert_eq!(out.announce.len(), 1);
        assert!(out.settable.is_empty());
        assert!(out.gettable.is_empty());
    }

    #[test]
    fn describe_malformed_map_is_usage() {
        let mut mock = MockTransport::new();
        queue_any_tid(
            &mut mock,
            ip(),
            // Form 1 claims 2 EPCs but carries only 1.
            &response_frame(0, Esv::GET_RES, vec![prop(0x9D, &[2, 0x80])]),
        );
        let err = describe(&mut mock, ip(), device_eoj(), &CommonOpts::default())
            .expect_err("malformed property map should be a usage error");
        assert_eq!(err.kind(), ErrKind::Usage);
        assert_eq!(err.exit_code(), 1);
    }

    // -- raw ----------------------------------------------------------------

    #[test]
    fn raw_returns_sna_as_ok() {
        let mut mock = MockTransport::new();
        queue_any_tid(
            &mut mock,
            ip(),
            &response_frame(0, Esv::GET_SNA, vec![prop(0x80, &[])]),
        );
        let out = raw(
            &mut mock,
            ip(),
            device_eoj(),
            Esv::GET,
            &[(0x80, Vec::new())],
            false,
            &CommonOpts::default(),
        )
        .expect("raw should return an SNA response as Ok");
        assert_eq!(out.frame.src_ip.as_deref(), Some("192.0.2.1"));
        assert_eq!(out.frame.esv.as_deref(), Some("52"));
        assert_eq!(out.frame.properties.len(), 1);
        assert_eq!(out.frame.properties[0].epc, "80");
        let sent_tid = sent_frame(&mock, 0).tid().expect("sent frame has a TID");
        assert_eq!(out.frame.tid, Some(sent_tid));
        let expected = response_frame(sent_tid, Esv::GET_SNA, vec![prop(0x80, &[])]);
        assert_eq!(out.frame_hex, codec::to_hex(&expected.build()));
    }

    #[test]
    fn raw_timeout_is_timeout_error() {
        let mut mock = MockTransport::new();
        let err = raw(
            &mut mock,
            ip(),
            device_eoj(),
            Esv::GET,
            &[(0x80, Vec::new())],
            false,
            &CommonOpts::default(),
        )
        .expect_err("raw with no response should time out");
        assert_eq!(err.kind(), ErrKind::Timeout);
        assert_eq!(err.exit_code(), 3);
    }

    #[test]
    fn raw_nowait_returns_sent_frame() {
        let mut mock = MockTransport::new();
        let out = raw(
            &mut mock,
            ip(),
            device_eoj(),
            Esv::GET,
            &[(0x80, Vec::new())],
            true,
            &CommonOpts::default(),
        )
        .expect("raw nowait should succeed with no response queued");
        assert_eq!(out.frame.src_ip, None);
        assert_eq!(out.frame.esv.as_deref(), Some("62"));
        assert_eq!(out.frame_hex, codec::to_hex(&mock.sent_packets()[0].2));
        assert_eq!(sent_frame(&mock, 0).esv(), Some(Esv::GET));
    }

    #[test]
    fn raw_wait_discards_request_esv_frames() {
        // A GET (request) frame with a matching TID must not be adopted;
        // only the following SNA response qualifies.
        let mut mock = MockTransport::new();
        queue_any_tid(
            &mut mock,
            ip(),
            &response_frame(0, Esv::GET, vec![prop(0x80, &[0x30])]),
        );
        queue_any_tid(
            &mut mock,
            ip(),
            &response_frame(0, Esv::GET_SNA, vec![prop(0x80, &[])]),
        );
        let out = raw(
            &mut mock,
            ip(),
            device_eoj(),
            Esv::GET,
            &[(0x80, Vec::new())],
            false,
            &CommonOpts::default(),
        )
        .expect("raw should return the SNA after discarding the GET frame");
        assert_eq!(out.frame.esv.as_deref(), Some("52"));
    }

    #[test]
    fn raw_oversized_edt_is_usage_and_sends_nothing() {
        let mut mock = MockTransport::new();
        let err = raw(
            &mut mock,
            ip(),
            device_eoj(),
            Esv::GET,
            &[(0x80, vec![0u8; 256])],
            true,
            &CommonOpts::default(),
        )
        .expect_err("a 256-byte EDT exceeds the one-byte PDC");
        assert_eq!(err.kind(), ErrKind::Usage);
        assert!(mock.sent_packets().is_empty());
    }

    // -- listen -------------------------------------------------------------

    #[test]
    fn listen_answers_infc_and_emits_until_queue_drains() {
        let mut mock = MockTransport::new();
        mock.push_recv(ip(), ECHONET_PORT, vec![0x00, 0x01]); // garbage, discarded
        mock.queue_frame(
            ip(),
            &Frame::standard(
                0x2222,
                device_eoj(),
                CONTROLLER_EOJ,
                Esv::INFC,
                vec![prop(0x80, &[0x30]), prop(0x81, &[0x01])],
            ),
        );
        mock.queue_frame(
            ip(),
            &response_frame(0x3333, Esv::INF, vec![prop(0x80, &[0x31])]),
        );

        let stop = AtomicBool::new(false);
        let mut emitted: Vec<FrameOutput> = Vec::new();
        listen(&mut mock, &stop, &mut |frame| emitted.push(frame))
            .expect("listen should end Ok once the mock queue drains");

        assert_eq!(emitted.len(), 2);
        assert_eq!(emitted[0].esv.as_deref(), Some("74"));
        assert_eq!(emitted[0].src_ip.as_deref(), Some("192.0.2.1"));
        assert_eq!(emitted[1].esv.as_deref(), Some("73"));

        // Exactly one INFC_RES reply: same TID, SEOJ/DEOJ swapped, the same
        // EPC list with empty EDTs, addressed to the sender on port 3610.
        assert_eq!(mock.sent_packets().len(), 1);
        assert_eq!(mock.sent_packets()[0].0, ip());
        assert_eq!(mock.sent_packets()[0].1, ECHONET_PORT);
        let reply = sent_frame(&mock, 0);
        assert_eq!(reply.tid(), Some(0x2222));
        assert_eq!(reply.seoj(), Some(CONTROLLER_EOJ));
        assert_eq!(reply.deoj(), Some(device_eoj()));
        assert_eq!(reply.esv(), Some(Esv::INFC_RES));
        assert_eq!(reply.properties(), vec![prop(0x80, &[]), prop(0x81, &[])]);
    }

    #[test]
    fn listen_honours_stop_flag_before_any_recv() {
        let mut mock = MockTransport::new();
        mock.queue_frame(
            ip(),
            &response_frame(0x3333, Esv::INF, vec![prop(0x80, &[0x31])]),
        );
        let stop = AtomicBool::new(true);
        let mut emitted: Vec<FrameOutput> = Vec::new();
        listen(&mut mock, &stop, &mut |frame| emitted.push(frame))
            .expect("listen should end Ok immediately when stop is set");
        assert!(emitted.is_empty());
        assert!(mock.sent_packets().is_empty());
        assert_eq!(mock.pending(), 1);
    }
}
