//! ECHONET Lite フレーム層（依存ゼロ・ロスレス）。
//!
//! 未知の EHD2 / ESV / EOJ / EPC でも壊さず、EDT を生バイトで保持する。
//! 値のデコード・名前解決・値域検証はここには入れない（`spec.rs` の担当）。

use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

pub type Eoj = [u8; 3];

pub const EHD1: u8 = 0x10;
pub const EHD2_STANDARD: u8 = 0x81;
pub const EHD2_ARBITRARY: u8 = 0x82;

pub const CONTROLLER_EOJ: Eoj = [0x05, 0xFF, 0x01];
pub const NODE_PROFILE_EOJ: Eoj = [0x0E, 0xF0, 0x01];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Property {
    pub epc: u8,
    pub edt: Vec<u8>,
}

// ---------------------------------------------------------------------------
// CodecError
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodecError(String);

impl CodecError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CodecError {}

pub type CodecResult<T> = Result<T, CodecError>;

// ---------------------------------------------------------------------------
// Esv
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Esv(pub u8);

impl Esv {
    pub const SET_I: Self = Self(0x60);
    pub const SET_C: Self = Self(0x61);
    pub const GET: Self = Self(0x62);
    pub const INF_REQ: Self = Self(0x63);
    pub const SET_GET: Self = Self(0x6E);
    pub const SET_RES: Self = Self(0x71);
    pub const GET_RES: Self = Self(0x72);
    pub const INF: Self = Self(0x73);
    pub const INFC: Self = Self(0x74);
    pub const INFC_RES: Self = Self(0x7A);
    pub const SETGET_RES: Self = Self(0x7E);
    pub const SET_I_SNA: Self = Self(0x50);
    pub const SET_C_SNA: Self = Self(0x51);
    pub const GET_SNA: Self = Self(0x52);
    pub const INF_SNA: Self = Self(0x53);
    pub const SETGET_SNA: Self = Self(0x5E);

    pub fn from_u8(v: u8) -> Self {
        Self(v)
    }

    pub fn to_u8(self) -> u8 {
        self.0
    }

    pub fn get(self) -> u8 {
        self.0
    }

    pub fn name(self) -> Option<&'static str> {
        match self.0 {
            0x60 => Some("SetI"),
            0x61 => Some("SetC"),
            0x62 => Some("Get"),
            0x63 => Some("InfReq"),
            0x6E => Some("SetGet"),
            0x71 => Some("SetRes"),
            0x72 => Some("GetRes"),
            0x73 => Some("Inf"),
            0x74 => Some("InfC"),
            0x7A => Some("InfCRes"),
            0x7E => Some("SetGetRes"),
            0x50 => Some("SetISna"),
            0x51 => Some("SetCSna"),
            0x52 => Some("GetSna"),
            0x53 => Some("InfSna"),
            0x5E => Some("SetGetSna"),
            _ => None,
        }
    }

    pub fn is_response(self) -> bool {
        // 応答集合は Set_Res/Get_Res/INF/INFC_Res/SetGet_Res のみ。
        // INFC(0x74) は要求型サービスであり含めない（docs/spec.md の採用条件参照）。
        matches!(self.0, 0x71 | 0x72 | 0x73 | 0x7A | 0x7E)
    }

    pub fn is_sna(self) -> bool {
        matches!(self.0, 0x50 | 0x51 | 0x52 | 0x53 | 0x5E)
    }

    pub fn is_request(self) -> bool {
        matches!(self.0, 0x60 | 0x61 | 0x62 | 0x63 | 0x6E)
    }
}

// ---------------------------------------------------------------------------
// Edata / Frame
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edata {
    Standard {
        tid: u16,
        seoj: Eoj,
        deoj: Eoj,
        esv: Esv,
        props: Vec<Property>,
    },
    SetGet {
        tid: u16,
        seoj: Eoj,
        deoj: Eoj,
        esv: Esv,
        set_props: Vec<Property>,
        get_props: Vec<Property>,
    },
    Arbitrary {
        tid: u16,
        payload: Vec<u8>,
    },
    Unknown {
        payload: Vec<u8>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub ehd1: u8,
    pub ehd2: u8,
    pub edata: Edata,
}

impl Frame {
    pub const EHD1: u8 = 0x10;
    pub const EHD2_STANDARD: u8 = 0x81;
    pub const EHD2_ARBITRARY: u8 = 0x82;

    pub fn standard(tid: u16, seoj: Eoj, deoj: Eoj, esv: Esv, props: Vec<Property>) -> Self {
        Self {
            ehd1: Self::EHD1,
            ehd2: Self::EHD2_STANDARD,
            edata: Edata::Standard {
                tid,
                seoj,
                deoj,
                esv,
                props,
            },
        }
    }

    pub fn set_get(
        tid: u16,
        seoj: Eoj,
        deoj: Eoj,
        esv: Esv,
        set_props: Vec<Property>,
        get_props: Vec<Property>,
    ) -> Self {
        Self {
            ehd1: Self::EHD1,
            ehd2: Self::EHD2_STANDARD,
            edata: Edata::SetGet {
                tid,
                seoj,
                deoj,
                esv,
                set_props,
                get_props,
            },
        }
    }

    pub fn parse(bytes: &[u8]) -> CodecResult<Self> {
        if bytes.len() < 2 {
            return Err(CodecError::new(format!(
                "frame too short: {} byte(s), need at least 2",
                bytes.len()
            )));
        }
        let ehd1 = match bytes.first() {
            Some(v) => *v,
            None => return Err(CodecError::new("frame too short: missing EHD1")),
        };
        let ehd2 = match bytes.get(1) {
            Some(v) => *v,
            None => return Err(CodecError::new("frame too short: missing EHD2")),
        };
        if ehd1 != Self::EHD1 {
            return Err(CodecError::new(format!(
                "invalid EHD1: 0x{ehd1:02X} (expected 0x{:02X})",
                Self::EHD1
            )));
        }

        match ehd2 {
            Self::EHD2_STANDARD => Self::parse_standard(bytes, ehd1, ehd2),
            Self::EHD2_ARBITRARY => {
                if bytes.len() < 4 {
                    return Err(CodecError::new(format!(
                        "arbitrary frame too short: {} byte(s), need at least 4",
                        bytes.len()
                    )));
                }
                let tid = read_u16_be(bytes, 2)?;
                let payload = bytes.get(4..).unwrap_or(&[]).to_vec();
                Ok(Self {
                    ehd1,
                    ehd2,
                    edata: Edata::Arbitrary { tid, payload },
                })
            }
            _ => Ok(Self {
                ehd1,
                ehd2,
                edata: Edata::Unknown {
                    payload: bytes.get(2..).unwrap_or(&[]).to_vec(),
                },
            }),
        }
    }

    fn parse_standard(bytes: &[u8], ehd1: u8, ehd2: u8) -> CodecResult<Self> {
        // EHD(2) + TID(2) + SEOJ(3) + DEOJ(3) + ESV(1) + OPC(1) = 12
        if bytes.len() < 12 {
            return Err(CodecError::new(format!(
                "standard frame too short: {} byte(s), need at least 12",
                bytes.len()
            )));
        }
        let tid = read_u16_be(bytes, 2)?;
        let seoj = read_eoj(bytes, 4)?;
        let deoj = read_eoj(bytes, 7)?;
        let esv_byte = match bytes.get(10) {
            Some(v) => *v,
            None => return Err(CodecError::new("standard frame too short: missing ESV")),
        };
        let esv = Esv::from_u8(esv_byte);

        if matches!(esv_byte, 0x6E | 0x7E | 0x5E) {
            let (set_props, pos) = parse_properties(bytes, 11)?;
            let opc_get = match bytes.get(pos) {
                Some(v) => *v,
                None => {
                    return Err(CodecError::new(
                        "SetGet frame truncated: missing OPCGet after set properties",
                    ))
                }
            };
            let (get_props, end) = parse_n_properties(bytes, pos + 1, opc_get)?;
            if bytes.get(end..).is_some_and(|rest| !rest.is_empty()) {
                return Err(CodecError::new(format!(
                    "SetGet frame has {} trailing byte(s)",
                    bytes.len() - end
                )));
            }
            Ok(Self {
                ehd1,
                ehd2,
                edata: Edata::SetGet {
                    tid,
                    seoj,
                    deoj,
                    esv,
                    set_props,
                    get_props,
                },
            })
        } else {
            let (props, end) = parse_properties(bytes, 11)?;
            if bytes.get(end..).is_some_and(|rest| !rest.is_empty()) {
                return Err(CodecError::new(format!(
                    "standard frame has {} trailing byte(s) (OPC mismatch)",
                    bytes.len() - end
                )));
            }
            Ok(Self {
                ehd1,
                ehd2,
                edata: Edata::Standard {
                    tid,
                    seoj,
                    deoj,
                    esv,
                    props,
                },
            })
        }
    }

    pub fn build(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.push(self.ehd1);
        out.push(self.ehd2);
        match &self.edata {
            Edata::Standard {
                tid,
                seoj,
                deoj,
                esv,
                props,
            } => {
                push_u16_be(&mut out, *tid);
                out.extend_from_slice(seoj);
                out.extend_from_slice(deoj);
                out.push(esv.to_u8());
                push_count(&mut out, props.len());
                for prop in props {
                    push_property(&mut out, prop);
                }
            }
            Edata::SetGet {
                tid,
                seoj,
                deoj,
                esv,
                set_props,
                get_props,
            } => {
                push_u16_be(&mut out, *tid);
                out.extend_from_slice(seoj);
                out.extend_from_slice(deoj);
                out.push(esv.to_u8());
                push_count(&mut out, set_props.len());
                for prop in set_props {
                    push_property(&mut out, prop);
                }
                push_count(&mut out, get_props.len());
                for prop in get_props {
                    push_property(&mut out, prop);
                }
            }
            Edata::Arbitrary { tid, payload } => {
                push_u16_be(&mut out, *tid);
                out.extend_from_slice(payload);
            }
            Edata::Unknown { payload } => {
                out.extend_from_slice(payload);
            }
        }
        out
    }

    pub fn tid(&self) -> Option<u16> {
        match &self.edata {
            Edata::Standard { tid, .. }
            | Edata::SetGet { tid, .. }
            | Edata::Arbitrary { tid, .. } => Some(*tid),
            Edata::Unknown { .. } => None,
        }
    }

    pub fn esv(&self) -> Option<Esv> {
        match &self.edata {
            Edata::Standard { esv, .. } | Edata::SetGet { esv, .. } => Some(*esv),
            Edata::Arbitrary { .. } | Edata::Unknown { .. } => None,
        }
    }

    pub fn seoj(&self) -> Option<Eoj> {
        match &self.edata {
            Edata::Standard { seoj, .. } | Edata::SetGet { seoj, .. } => Some(*seoj),
            Edata::Arbitrary { .. } | Edata::Unknown { .. } => None,
        }
    }

    pub fn deoj(&self) -> Option<Eoj> {
        match &self.edata {
            Edata::Standard { deoj, .. } | Edata::SetGet { deoj, .. } => Some(*deoj),
            Edata::Arbitrary { .. } | Edata::Unknown { .. } => None,
        }
    }

    pub fn properties(&self) -> Vec<Property> {
        match &self.edata {
            Edata::Standard { props, .. } => props.clone(),
            Edata::SetGet {
                set_props,
                get_props,
                ..
            } => {
                let mut out = set_props.clone();
                out.extend(get_props.iter().cloned());
                out
            }
            Edata::Arbitrary { .. } | Edata::Unknown { .. } => Vec::new(),
        }
    }

    pub fn is_standard_format(&self) -> bool {
        matches!(self.edata, Edata::Standard { .. } | Edata::SetGet { .. })
    }
}

// ---------------------------------------------------------------------------
// parse helpers (境界チェックのみ。panic させない)
// ---------------------------------------------------------------------------

fn read_u16_be(bytes: &[u8], offset: usize) -> CodecResult<u16> {
    let slice = bytes.get(offset..offset + 2).ok_or_else(|| {
        CodecError::new(format!(
            "truncated frame: need 2 bytes at offset {offset}, have {}",
            bytes.len()
        ))
    })?;
    let hi = slice.first().copied().unwrap_or(0);
    let lo = slice.get(1).copied().unwrap_or(0);
    Ok(((hi as u16) << 8) | (lo as u16))
}

fn read_eoj(bytes: &[u8], offset: usize) -> CodecResult<Eoj> {
    let slice = bytes.get(offset..offset + 3).ok_or_else(|| {
        CodecError::new(format!(
            "truncated frame: need 3 bytes at offset {offset}, have {}",
            bytes.len()
        ))
    })?;
    let b0 = slice.first().copied().unwrap_or(0);
    let b1 = slice.get(1).copied().unwrap_or(0);
    let b2 = slice.get(2).copied().unwrap_or(0);
    Ok([b0, b1, b2])
}

/// 指定位置の OPC を読み、その数のプロパティを解析する。
/// 戻り値: (props, 次の開始位置)
fn parse_properties(bytes: &[u8], pos: usize) -> CodecResult<(Vec<Property>, usize)> {
    let opc = match bytes.get(pos) {
        Some(v) => *v,
        None => {
            return Err(CodecError::new(format!(
                "truncated frame: missing OPC at offset {pos}"
            )))
        }
    };
    parse_n_properties(bytes, pos + 1, opc)
}

fn parse_n_properties(
    bytes: &[u8],
    start: usize,
    count: u8,
) -> CodecResult<(Vec<Property>, usize)> {
    let mut props = Vec::new();
    let mut pos = start;
    for _ in 0..count {
        let epc = match bytes.get(pos) {
            Some(v) => *v,
            None => {
                return Err(CodecError::new(format!(
                    "truncated frame: missing EPC at offset {pos} (property {}/{count})",
                    props.len() + 1
                )))
            }
        };
        let pdc = match bytes.get(pos + 1) {
            Some(v) => *v,
            None => {
                return Err(CodecError::new(format!(
                    "truncated frame: missing PDC for EPC 0x{epc:02X} at offset {}",
                    pos + 1
                )))
            }
        };
        let edt_start = pos + 2;
        let edt_end = edt_start + usize::from(pdc);
        let edt_slice = bytes.get(edt_start..edt_end).ok_or_else(|| {
            CodecError::new(format!(
                "truncated frame: EDT for EPC 0x{epc:02X} needs {pdc} byte(s) at offset {edt_start}, only {} available",
                bytes.len().saturating_sub(edt_start)
            ))
        })?;
        props.push(Property {
            epc,
            edt: edt_slice.to_vec(),
        });
        pos = edt_end;
    }
    Ok((props, pos))
}

fn push_u16_be(out: &mut Vec<u8>, v: u16) {
    out.push((v >> 8) as u8);
    out.push(v as u8);
}

fn push_count(out: &mut Vec<u8>, len: usize) {
    // OPC は 1 バイト。255 件超は規格外だが、build は Vec を返す契約のため
    // 飽和させず下位 8 bit を書く（parse 側の往復対象は規格内のみ）。
    out.push(len as u8);
}

fn push_property(out: &mut Vec<u8>, prop: &Property) {
    out.push(prop.epc);
    out.push(prop.edt.len() as u8);
    out.extend_from_slice(&prop.edt);
}

// ---------------------------------------------------------------------------
// TID 生成
// ---------------------------------------------------------------------------

pub fn generate_tid() -> u16 {
    let nanos: u64 = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let pid = u64::from(std::process::id());
    // 時刻ナノ秒と PID を混ぜ、下位 16 bit を取る。0 にはならないよう 1 に潰す。
    let mixed =
        nanos ^ pid.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (pid << 16) ^ nanos.rotate_left(17);
    let tid = (mixed & 0xFFFF) as u16;
    if tid == 0 {
        1
    } else {
        tid
    }
}

// ---------------------------------------------------------------------------
// hex / EOJ / EPC / ESV の書式変換
// ---------------------------------------------------------------------------

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// 前後の空白と任意の `0x` / `0X` 接頭辞を取り除いた残りを返す。
fn strip_hex_prefix(s: &str) -> &str {
    let trimmed = s.trim();
    if let Some(rest) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        rest
    } else {
        trimmed
    }
}

fn parse_fixed_hex(s: &str, digits: usize, what: &str) -> Result<Vec<u8>, String> {
    let body = strip_hex_prefix(s);
    if body.len() != digits {
        return Err(format!(
            "invalid {what}: expected exactly {digits} hex digits, got {:?}",
            body
        ));
    }
    let bytes = body.as_bytes();
    let expected_bytes = digits / 2;
    let mut out = Vec::with_capacity(expected_bytes);
    let mut i = 0;
    while i < digits {
        let hi_byte = bytes
            .get(i)
            .copied()
            .ok_or_else(|| format!("invalid {what}: non-hex character in {s:?}"))?;
        let hi = hex_val(hi_byte)
            .ok_or_else(|| format!("invalid {what}: non-hex character in {s:?}"))?;
        let lo_byte = bytes
            .get(i + 1)
            .copied()
            .ok_or_else(|| format!("invalid {what}: non-hex character in {s:?}"))?;
        let lo = hex_val(lo_byte)
            .ok_or_else(|| format!("invalid {what}: non-hex character in {s:?}"))?;
        out.push((hi << 4) | lo);
        i += 2;
    }
    Ok(out)
}

pub fn parse_eoj(s: &str) -> Result<Eoj, String> {
    let v = parse_fixed_hex(s, 6, "EOJ")?;
    let b0 = v.first().copied().unwrap_or(0);
    let b1 = v.get(1).copied().unwrap_or(0);
    let b2 = v.get(2).copied().unwrap_or(0);
    Ok([b0, b1, b2])
}

pub fn parse_epc(s: &str) -> Result<u8, String> {
    let v = parse_fixed_hex(s, 2, "EPC")?;
    Ok(v.first().copied().unwrap_or(0))
}

pub fn parse_esv(s: &str) -> Result<Esv, String> {
    let trimmed = s.trim();
    // hex 解釈を優先: 接頭辞を除いてちょうど 2 桁の hex ならそちらで解釈する。
    let body = strip_hex_prefix(trimmed);
    if body.len() == 2 && body.bytes().all(|b| hex_val(b).is_some()) {
        return parse_epc(trimmed).map(Esv::from_u8);
    }
    let lower = trimmed.to_ascii_lowercase();
    let esv = match lower.as_str() {
        "seti" => Esv::SET_I,
        "setc" => Esv::SET_C,
        "get" => Esv::GET,
        "inf_req" | "infreq" => Esv::INF_REQ,
        "setget" | "set_get" => Esv::SET_GET,
        "set_res" | "setres" => Esv::SET_RES,
        "get_res" | "getres" => Esv::GET_RES,
        "inf" => Esv::INF,
        "infc" | "inf_c" => Esv::INFC,
        "infc_res" | "infcres" | "inf_c_res" => Esv::INFC_RES,
        "setget_res" | "setgetres" | "set_get_res" => Esv::SETGET_RES,
        "seti_sna" | "setisna" => Esv::SET_I_SNA,
        "setc_sna" | "setcsna" => Esv::SET_C_SNA,
        "get_sna" | "getsna" => Esv::GET_SNA,
        "inf_sna" | "infsna" => Esv::INF_SNA,
        "setget_sna" | "setgetsna" | "set_get_sna" => Esv::SETGET_SNA,
        _ => {
            return Err(format!(
                "invalid ESV: {s:?} is neither 2-digit hex nor a known ESV name"
            ))
        }
    };
    Ok(esv)
}

pub fn format_eoj(eoj: Eoj) -> String {
    to_hex(&eoj)
}

pub fn format_epc(epc: u8) -> String {
    format!("{epc:02x}")
}

pub fn format_esv(esv: Esv) -> String {
    format!("{:02x}", esv.to_u8())
}

pub fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let hi = HEX.get((b >> 4) as usize).copied().unwrap_or(b'0');
        let lo = HEX.get((b & 0x0F) as usize).copied().unwrap_or(b'0');
        out.push(hi as char);
        out.push(lo as char);
    }
    out
}

pub fn parse_hex(s: &str) -> Result<Vec<u8>, String> {
    let body = strip_hex_prefix(s);
    if body.is_empty() {
        return Ok(Vec::new());
    }
    if !body.len().is_multiple_of(2) {
        return Err(format!(
            "invalid hex: expected an even number of digits, got {} in {s:?}",
            body.len()
        ));
    }
    let bytes = body.as_bytes();
    let mut out = Vec::with_capacity(body.len() / 2);
    let mut i = 0;
    while i < bytes.len() {
        let hi_byte = bytes
            .get(i)
            .copied()
            .ok_or_else(|| format!("invalid hex: non-hex character in {s:?}"))?;
        let hi =
            hex_val(hi_byte).ok_or_else(|| format!("invalid hex: non-hex character in {s:?}"))?;
        let lo_byte = bytes
            .get(i + 1)
            .copied()
            .ok_or_else(|| format!("invalid hex: non-hex character in {s:?}"))?;
        let lo =
            hex_val(lo_byte).ok_or_else(|| format!("invalid hex: non-hex character in {s:?}"))?;
        out.push((hi << 4) | lo);
        i += 2;
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn standard_bytes() -> Vec<u8> {
        // EHD=10 81, TID=1234, SEOJ=013001, DEOJ=05FF01, ESV=62(Get), OPC=2
        //  prop: EPC=80 PDC=1 EDT=30 ; EPC=81 PDC=2 EDT=01FF
        vec![
            0x10, 0x81, 0x12, 0x34, 0x01, 0x30, 0x01, 0x05, 0xFF, 0x01, 0x62, 0x02, 0x80, 0x01,
            0x30, 0x81, 0x02, 0x01, 0xFF,
        ]
    }

    fn setget_bytes() -> Vec<u8> {
        // ESV=6E(SetGet), OPCSet=1: EPC=80 PDC=1 EDT=30
        // OPCGet=2: EPC=81 PDC=1 EDT=31 ; EPC=82 PDC=0
        vec![
            0x10, 0x81, 0x00, 0x2A, 0x05, 0xFF, 0x01, 0x01, 0x30, 0x01, 0x6E, 0x01, 0x80, 0x01,
            0x30, 0x02, 0x81, 0x01, 0x31, 0x82, 0x00,
        ]
    }

    #[test]
    fn standard_round_trip_byte_exact() {
        let bytes = standard_bytes();
        let frame = Frame::parse(&bytes).expect("standard frame should parse");
        assert_eq!(frame.build(), bytes);
        assert_eq!(frame.tid(), Some(0x1234));
        assert_eq!(frame.esv(), Some(Esv::GET));
        assert_eq!(frame.seoj(), Some([0x01, 0x30, 0x01]));
        assert_eq!(frame.deoj(), Some(CONTROLLER_EOJ));
        assert!(frame.is_standard_format());
        assert_eq!(
            frame.properties(),
            vec![
                Property {
                    epc: 0x80,
                    edt: vec![0x30]
                },
                Property {
                    epc: 0x81,
                    edt: vec![0x01, 0xFF]
                },
            ]
        );
    }

    #[test]
    fn standard_constructor_round_trip() {
        let frame = Frame::standard(
            0xBEEF,
            [0x01, 0x30, 0x01],
            CONTROLLER_EOJ,
            Esv::SET_C,
            vec![Property {
                epc: 0x80,
                edt: vec![0x31],
            }],
        );
        assert_eq!(frame.ehd1, 0x10);
        assert_eq!(frame.ehd2, 0x81);
        let parsed = Frame::parse(&frame.build()).expect("built frame should parse");
        assert_eq!(parsed, frame);
    }

    #[test]
    fn standard_empty_props_round_trip() {
        let bytes = vec![
            0x10, 0x81, 0x00, 0x01, 0x05, 0xFF, 0x01, 0x0E, 0xF0, 0x01, 0x71, 0x00,
        ];
        let frame = Frame::parse(&bytes).expect("OPC=0 frame should parse");
        assert_eq!(frame.build(), bytes);
        assert_eq!(frame.deoj(), Some(NODE_PROFILE_EOJ));
        assert!(frame.properties().is_empty());
    }

    #[test]
    fn setget_round_trip() {
        let bytes = setget_bytes();
        let frame = Frame::parse(&bytes).expect("SetGet frame should parse");
        assert_eq!(frame.build(), bytes);
        assert!(frame.is_standard_format());
        assert_eq!(frame.esv(), Some(Esv::SET_GET));
        // properties() は set + get 連結
        assert_eq!(
            frame.properties(),
            vec![
                Property {
                    epc: 0x80,
                    edt: vec![0x30]
                },
                Property {
                    epc: 0x81,
                    edt: vec![0x31]
                },
                Property {
                    epc: 0x82,
                    edt: vec![]
                },
            ]
        );
        match &frame.edata {
            Edata::SetGet {
                set_props,
                get_props,
                ..
            } => {
                assert_eq!(set_props.len(), 1);
                assert_eq!(get_props.len(), 2);
            }
            other => panic!("expected SetGet, got {other:?}"),
        }
    }

    #[test]
    fn setget_constructor_round_trip() {
        let frame = Frame::set_get(
            0x0007,
            CONTROLLER_EOJ,
            [0x01, 0x30, 0x01],
            Esv::SETGET_RES,
            vec![Property {
                epc: 0x80,
                edt: vec![],
            }],
            vec![Property {
                epc: 0x81,
                edt: vec![0x42],
            }],
        );
        let parsed = Frame::parse(&frame.build()).expect("built SetGet should parse");
        assert_eq!(parsed, frame);
    }

    #[test]
    fn arbitrary_round_trip() {
        let bytes = vec![0x10, 0x82, 0xAB, 0xCD, 0x01, 0x02, 0x03];
        let frame = Frame::parse(&bytes).expect("arbitrary frame should parse");
        assert_eq!(frame.build(), bytes);
        assert_eq!(frame.tid(), Some(0xABCD));
        assert_eq!(frame.esv(), None);
        assert_eq!(frame.seoj(), None);
        assert_eq!(frame.deoj(), None);
        assert!(!frame.is_standard_format());
        assert!(frame.properties().is_empty());
        match &frame.edata {
            Edata::Arbitrary { tid, payload } => {
                assert_eq!(*tid, 0xABCD);
                assert_eq!(payload, &vec![0x01, 0x02, 0x03]);
            }
            other => panic!("expected Arbitrary, got {other:?}"),
        }
    }

    #[test]
    fn arbitrary_minimal_round_trip() {
        let bytes = vec![0x10, 0x82, 0x00, 0x00];
        let frame = Frame::parse(&bytes).expect("minimal arbitrary should parse");
        assert_eq!(frame.build(), bytes);
    }

    #[test]
    fn unknown_ehd2_round_trip_lossless() {
        let bytes = vec![0x10, 0x99, 0xDE, 0xAD, 0xBE, 0xEF];
        let frame = Frame::parse(&bytes).expect("unknown EHD2 should parse losslessly");
        assert_eq!(frame.build(), bytes);
        assert_eq!(frame.ehd2, 0x99);
        assert_eq!(frame.tid(), None);
        assert!(!frame.is_standard_format());
        match &frame.edata {
            Edata::Unknown { payload } => {
                assert_eq!(payload, &vec![0xDE, 0xAD, 0xBE, 0xEF]);
            }
            other => panic!("expected Unknown, got {other:?}"),
        }
        // EHD のみ（payload 空）もロスレス
        let bare = vec![0x10, 0x83];
        let frame = Frame::parse(&bare).expect("bare unknown EHD2 should parse");
        assert_eq!(frame.build(), bare);
    }

    #[test]
    fn unknown_esv_preserved() {
        let mut bytes = standard_bytes();
        bytes[10] = 0xFF;
        let frame = Frame::parse(&bytes).expect("unknown ESV should parse");
        assert_eq!(frame.build(), bytes);
        let esv = frame.esv().expect("standard frame has ESV");
        assert_eq!(esv, Esv::from_u8(0xFF));
        assert_eq!(esv.name(), None);
        assert!(!esv.is_response());
        assert!(!esv.is_sna());
        assert!(!esv.is_request());
    }

    #[test]
    fn esv_all_256_values_round_trip() {
        for v in 0u8..=255 {
            assert_eq!(Esv::from_u8(v).to_u8(), v);
            assert_eq!(Esv::from_u8(v).get(), v);
        }
    }

    #[test]
    fn esv_classification_and_names() {
        assert!(Esv::SET_I.is_request());
        assert!(Esv::SET_C.is_request());
        assert!(Esv::GET.is_request());
        assert!(Esv::INF_REQ.is_request());
        assert!(Esv::SET_GET.is_request());
        assert!(Esv::SET_RES.is_response());
        assert!(Esv::GET_RES.is_response());
        assert!(Esv::INF.is_response());
        assert!(!Esv::INFC.is_response());
        assert!(Esv::INFC_RES.is_response());
        assert!(Esv::SETGET_RES.is_response());
        assert!(Esv::SET_I_SNA.is_sna());
        assert!(Esv::SET_C_SNA.is_sna());
        assert!(Esv::GET_SNA.is_sna());
        assert!(Esv::INF_SNA.is_sna());
        assert!(Esv::SETGET_SNA.is_sna());
        assert!(!Esv::SET_I.is_response());
        assert!(!Esv::SET_RES.is_request());
        assert!(!Esv::GET_SNA.is_response());
        assert_eq!(Esv::SET_I.name(), Some("SetI"));
        assert_eq!(Esv::SET_C.name(), Some("SetC"));
        assert_eq!(Esv::GET.name(), Some("Get"));
        assert_eq!(Esv::INF_REQ.name(), Some("InfReq"));
        assert_eq!(Esv::SET_GET.name(), Some("SetGet"));
        assert_eq!(Esv::SET_RES.name(), Some("SetRes"));
        assert_eq!(Esv::GET_RES.name(), Some("GetRes"));
        assert_eq!(Esv::INF.name(), Some("Inf"));
        assert_eq!(Esv::INFC.name(), Some("InfC"));
        assert_eq!(Esv::INFC_RES.name(), Some("InfCRes"));
        assert_eq!(Esv::SETGET_RES.name(), Some("SetGetRes"));
        assert_eq!(Esv::SET_I_SNA.name(), Some("SetISna"));
        assert_eq!(Esv::SET_C_SNA.name(), Some("SetCSna"));
        assert_eq!(Esv::GET_SNA.name(), Some("GetSna"));
        assert_eq!(Esv::INF_SNA.name(), Some("InfSna"));
        assert_eq!(Esv::SETGET_SNA.name(), Some("SetGetSna"));
        assert_eq!(Esv::from_u8(0x00).name(), None);
    }

    #[test]
    fn truncated_and_invalid_frames_err_without_panic() {
        // 2 バイト未満
        assert!(Frame::parse(&[]).is_err());
        assert!(Frame::parse(&[0x10]).is_err());
        // EHD1 不正
        assert!(Frame::parse(&[0x11, 0x81, 0x00, 0x01]).is_err());
        assert!(Frame::parse(&[0x00, 0x82, 0x00, 0x01]).is_err());
        // 標準フレームが最低 12 バイト未満
        assert!(Frame::parse(&standard_bytes()[..11]).is_err());
        assert!(Frame::parse(&[0x10, 0x81, 0x12, 0x34]).is_err());
        // 任意電文が最低 4 バイト未満
        assert!(Frame::parse(&[0x10, 0x82, 0x12]).is_err());
        // PDC 超過（EDT 不足）: EPC=80 PDC=5 だが EDT は 1 バイトだけ
        let pdc_over = vec![
            0x10, 0x81, 0x00, 0x01, 0x05, 0xFF, 0x01, 0x01, 0x30, 0x01, 0x62, 0x01, 0x80, 0x05,
            0x30,
        ];
        assert!(Frame::parse(&pdc_over).is_err());
        // PDC 自体が欠落（truncated property header）
        let missing_pdc = vec![
            0x10, 0x81, 0x00, 0x01, 0x05, 0xFF, 0x01, 0x01, 0x30, 0x01, 0x62, 0x01, 0x80,
        ];
        assert!(Frame::parse(&missing_pdc).is_err());
        // OPC 不一致: OPC=1 なのに末尾に余分なバイト（EDT の後も残る）
        let mut trailing = standard_bytes();
        trailing[11] = 0x01; // OPC=1 にし、2 件目分が余分になる
        assert!(Frame::parse(&trailing).is_err());
        // 完全なフレームに余分な 1 バイト
        let mut extra = standard_bytes();
        extra.push(0x00);
        assert!(Frame::parse(&extra).is_err());
        // OPC が実数より多い（プロパティ途中で切断）
        let mut opc_over = standard_bytes();
        opc_over[11] = 0x03;
        assert!(Frame::parse(&opc_over).is_err());
        // SetGet: OPCGet が欠落
        let mut setget_trunc = setget_bytes();
        // set prop (80 01 30) の直後で切る
        setget_trunc.truncate(15);
        assert!(Frame::parse(&setget_trunc).is_err());
        // SetGet: 末尾余分
        let mut setget_extra = setget_bytes();
        setget_extra.push(0xFF);
        assert!(Frame::parse(&setget_extra).is_err());
    }

    #[test]
    fn parse_eoj_cases() {
        assert_eq!(parse_eoj("013001"), Ok([0x01, 0x30, 0x01]));
        assert_eq!(parse_eoj("0x013001"), Ok([0x01, 0x30, 0x01]));
        assert_eq!(parse_eoj("0X05FF01"), Ok([0x05, 0xFF, 0x01]));
        assert_eq!(parse_eoj("0eF001"), Ok([0x0E, 0xF0, 0x01]));
        assert!(parse_eoj("01301").is_err()); // 5 桁
        assert!(parse_eoj("0130001").is_err()); // 7 桁
        assert!(parse_eoj("01300G").is_err()); // 非 hex
        assert!(parse_eoj("").is_err());
        assert!(parse_eoj("0x").is_err());
        assert_eq!(format_eoj([0x01, 0x30, 0x01]), "013001");
        assert_eq!(format_eoj(CONTROLLER_EOJ), "05ff01");
        assert_eq!(format_eoj(NODE_PROFILE_EOJ), "0ef001");
    }

    #[test]
    fn parse_epc_cases() {
        assert_eq!(parse_epc("80"), Ok(0x80));
        assert_eq!(parse_epc("0x9D"), Ok(0x9D));
        assert_eq!(parse_epc("0Xff"), Ok(0xFF));
        assert!(parse_epc("8").is_err());
        assert!(parse_epc("800").is_err());
        assert!(parse_epc("GG").is_err());
        assert!(parse_epc("").is_err());
        assert_eq!(format_epc(0x80), "80");
        assert_eq!(format_epc(0x05), "05");
    }

    #[test]
    fn parse_esv_cases() {
        // hex（優先）
        assert_eq!(parse_esv("62"), Ok(Esv::GET));
        assert_eq!(parse_esv("0x62"), Ok(Esv::GET));
        assert_eq!(parse_esv("0X7A"), Ok(Esv::INFC_RES));
        assert_eq!(parse_esv("ff"), Ok(Esv::from_u8(0xFF)));
        // 名前（大小無視）
        assert_eq!(parse_esv("seti"), Ok(Esv::SET_I));
        assert_eq!(parse_esv("SetC"), Ok(Esv::SET_C));
        assert_eq!(parse_esv("GET"), Ok(Esv::GET));
        assert_eq!(parse_esv("inf_req"), Ok(Esv::INF_REQ));
        assert_eq!(parse_esv("InfReq"), Ok(Esv::INF_REQ));
        assert_eq!(parse_esv("setget"), Ok(Esv::SET_GET));
        assert_eq!(parse_esv("set_res"), Ok(Esv::SET_RES));
        assert_eq!(parse_esv("get_res"), Ok(Esv::GET_RES));
        assert_eq!(parse_esv("inf"), Ok(Esv::INF));
        assert_eq!(parse_esv("INFC"), Ok(Esv::INFC));
        assert_eq!(parse_esv("infc_res"), Ok(Esv::INFC_RES));
        assert_eq!(parse_esv("setget_res"), Ok(Esv::SETGET_RES));
        assert_eq!(parse_esv("seti_sna"), Ok(Esv::SET_I_SNA));
        assert_eq!(parse_esv("setc_sna"), Ok(Esv::SET_C_SNA));
        assert_eq!(parse_esv("get_sna"), Ok(Esv::GET_SNA));
        assert_eq!(parse_esv("inf_sna"), Ok(Esv::INF_SNA));
        assert_eq!(parse_esv("setget_sna"), Ok(Esv::SETGET_SNA));
        // 不正系
        assert!(parse_esv("bogus").is_err());
        assert!(parse_esv("6").is_err());
        assert!(parse_esv("623").is_err());
        assert!(parse_esv("").is_err());
        assert!(parse_esv("0xZZ").is_err());
        assert_eq!(format_esv(Esv::GET), "62");
        assert_eq!(format_esv(Esv::from_u8(0xAB)), "ab");
        // name() と parse_esv の往復（小文字化）
        for v in 0u8..=255 {
            if let Some(name) = Esv::from_u8(v).name() {
                assert_eq!(parse_esv(&name.to_ascii_lowercase()), Ok(Esv::from_u8(v)));
            }
        }
    }

    #[test]
    fn hex_cases() {
        assert_eq!(to_hex(&[0xDE, 0xAD]), "dead");
        assert_eq!(to_hex(&[]), "");
        assert_eq!(parse_hex("dead"), Ok(vec![0xDE, 0xAD]));
        assert_eq!(parse_hex("0xDEAD"), Ok(vec![0xDE, 0xAD]));
        assert_eq!(parse_hex("0X00ff"), Ok(vec![0x00, 0xFF]));
        assert_eq!(parse_hex(""), Ok(vec![]));
        assert_eq!(parse_hex("0x"), Ok(vec![]));
        assert!(parse_hex("abc").is_err()); // 奇数桁
        assert!(parse_hex("zz").is_err()); // 非 hex
        assert_eq!(
            parse_hex(&to_hex(&[0x10, 0x81, 0xFF])),
            Ok(vec![0x10, 0x81, 0xFF])
        );
    }

    #[test]
    fn generate_tid_is_nonzero() {
        for _ in 0..100 {
            assert_ne!(generate_tid(), 0);
        }
    }

    #[test]
    fn codec_error_display() {
        let err = CodecError::new("boom");
        assert_eq!(err.to_string(), "boom");
        let _: &dyn std::error::Error = &err;
    }

    #[test]
    fn constants_match_spec() {
        assert_eq!(Frame::EHD1, 0x10);
        assert_eq!(Frame::EHD2_STANDARD, 0x81);
        assert_eq!(Frame::EHD2_ARBITRARY, 0x82);
        assert_eq!(EHD1, 0x10);
        assert_eq!(CONTROLLER_EOJ, [0x05, 0xFF, 0x01]);
        assert_eq!(NODE_PROFILE_EOJ, [0x0E, 0xF0, 0x01]);
    }
}
