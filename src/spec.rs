//! Property dictionary (additive decoding layer).
//!
//! `codec` keeps EDT as raw bytes losslessly; this module attaches names,
//! value types and simple value decoding/encoding for the EPCs it knows.
//! Unknown EPCs simply have no entry: decoding yields `None` and encoding
//! is left to the caller (raw-hex fallback in `commands`).
//!
//! The dictionary is a declarative `&'static [PropSpec]` table so it can be
//! replaced wholesale by an MRA-generated static table later.

/// Value type of a property, as far as this dictionary layer understands it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueType {
    /// One-byte enumerated value: `(name, code)` candidates.
    Enum(&'static [(&'static str, u8)]),
    /// One-byte unsigned integer.
    U8,
    /// One-byte signed integer (two's complement).
    I8,
    /// Two-byte big-endian unsigned integer.
    U16Be,
    /// Opaque bytes: no decoding beyond the lossless `edt_hex`.
    Raw,
}

/// Static dictionary entry for one EPC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PropSpec {
    pub epc: u8,
    pub name: &'static str,
    pub value_type: ValueType,
    pub min: Option<i64>,
    pub max: Option<i64>,
}

const OPERATION_STATUS: &[(&str, u8)] = &[("on", 0x30), ("off", 0x31)];
const OPERATION_MODE: &[(&str, u8)] = &[
    ("auto", 0x41),
    ("cool", 0x42),
    ("heat", 0x43),
    ("dehumidify", 0x44),
    ("fan", 0x45),
];

/// The property dictionary. Only EPCs listed here are "known"; ranges are
/// left as `None` unless the specification table above states them.
pub const PROPS: &[PropSpec] = &[
    PropSpec {
        epc: 0x80,
        name: "operation_status",
        value_type: ValueType::Enum(OPERATION_STATUS),
        min: None,
        max: None,
    },
    PropSpec {
        epc: 0x81,
        name: "installation_location",
        value_type: ValueType::Raw,
        min: None,
        max: None,
    },
    PropSpec {
        epc: 0x82,
        name: "standard_version_info",
        value_type: ValueType::Raw,
        min: None,
        max: None,
    },
    PropSpec {
        epc: 0x83,
        name: "fault_status",
        value_type: ValueType::Raw,
        min: None,
        max: None,
    },
    PropSpec {
        epc: 0x88,
        name: "fault_description",
        value_type: ValueType::Raw,
        min: None,
        max: None,
    },
    PropSpec {
        epc: 0x8A,
        name: "manufacturer_code",
        value_type: ValueType::Raw,
        min: None,
        max: None,
    },
    PropSpec {
        epc: 0x9D,
        name: "status_change_announcement_property_map",
        value_type: ValueType::Raw,
        min: None,
        max: None,
    },
    PropSpec {
        epc: 0x9E,
        name: "set_property_map",
        value_type: ValueType::Raw,
        min: None,
        max: None,
    },
    PropSpec {
        epc: 0x9F,
        name: "get_property_map",
        value_type: ValueType::Raw,
        min: None,
        max: None,
    },
    PropSpec {
        epc: 0xD5,
        name: "instance_list",
        value_type: ValueType::Raw,
        min: None,
        max: None,
    },
    PropSpec {
        epc: 0xA0,
        name: "operation_mode",
        value_type: ValueType::Enum(OPERATION_MODE),
        min: None,
        max: None,
    },
    PropSpec {
        epc: 0xA3,
        name: "temperature_setting",
        value_type: ValueType::U8,
        min: None,
        max: None,
    },
    PropSpec {
        epc: 0xA4,
        name: "room_temperature",
        value_type: ValueType::I8,
        min: None,
        max: None,
    },
    PropSpec {
        epc: 0xA5,
        name: "room_humidity",
        value_type: ValueType::U8,
        min: None,
        max: None,
    },
    PropSpec {
        epc: 0xB0,
        name: "fan_speed",
        value_type: ValueType::Raw,
        min: None,
        max: None,
    },
];

/// Look up the dictionary entry for `epc`, if known.
pub fn lookup(epc: u8) -> Option<&'static PropSpec> {
    PROPS.iter().find(|spec| spec.epc == epc)
}

/// Decode an EDT into a JSON value according to the dictionary.
///
/// Returns `None` for an unknown EPC, empty EDT, `Raw` type, or a length
/// that does not match the declared type. Losslessness is preserved by the
/// caller keeping the raw `edt_hex` alongside.
pub fn decode_value(epc: u8, edt: &[u8]) -> Option<serde_json::Value> {
    let spec = lookup(epc)?;
    if edt.is_empty() {
        return None;
    }
    match spec.value_type {
        ValueType::Enum(candidates) => {
            if edt.len() != 1 {
                return None;
            }
            let byte = edt[0];
            match candidates.iter().find(|(_, code)| *code == byte) {
                Some((name, _)) => Some(serde_json::Value::String((*name).to_string())),
                None => Some(serde_json::Value::from(byte)),
            }
        }
        ValueType::U8 => {
            if edt.len() != 1 {
                return None;
            }
            Some(serde_json::Value::from(edt[0]))
        }
        ValueType::I8 => {
            if edt.len() != 1 {
                return None;
            }
            Some(serde_json::Value::from(edt[0] as i8))
        }
        ValueType::U16Be => {
            if edt.len() != 2 {
                return None;
            }
            let value = u16::from_be_bytes([edt[0], edt[1]]);
            Some(serde_json::Value::from(value))
        }
        ValueType::Raw => None,
    }
}

/// Encode a user-supplied string value for `epc` into EDT bytes, according
/// to the dictionary.
///
/// Only known EPCs are encodable here; an unknown EPC is an error. For
/// `Raw`-typed (and unknown) EPCs the raw-hex fallback is the caller's
/// (`commands`) responsibility: `0x`-prefixed input and unknown-EPC hex are
/// handled there, never here.
pub fn encode_value(epc: u8, input: &str) -> Result<Vec<u8>, String> {
    let spec =
        lookup(epc).ok_or_else(|| format!("unknown EPC 0x{epc:02x}: no dictionary entry"))?;
    encode_with_spec(spec, input)
}

fn encode_with_spec(spec: &PropSpec, input: &str) -> Result<Vec<u8>, String> {
    let epc = spec.epc;
    let input = input.trim();
    match spec.value_type {
        ValueType::Enum(candidates) => {
            if let Some((_, code)) = candidates
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(input))
            {
                return Ok(vec![*code]);
            }
            // Numeric fallback: decimal (or `0x`-prefixed hex), 0..=255.
            let parsed = parse_integer(input)?;
            if !(0..=255).contains(&parsed) {
                return Err(format!(
                    "value {parsed} out of range 0..=255 for EPC 0x{epc:02x}"
                ));
            }
            Ok(vec![parsed as u8])
        }
        ValueType::U8 => {
            let parsed = parse_integer(input)?;
            check_range(epc, parsed, 0, 255, spec)?;
            Ok(vec![parsed as u8])
        }
        ValueType::I8 => {
            let parsed = parse_integer(input)?;
            check_range(epc, parsed, -128, 127, spec)?;
            Ok(vec![(parsed as i8) as u8])
        }
        ValueType::U16Be => {
            let parsed = parse_integer(input)?;
            check_range(epc, parsed, 0, 65535, spec)?;
            Ok((parsed as u16).to_be_bytes().to_vec())
        }
        ValueType::Raw => Err(format!(
            "EPC 0x{epc:02x} ({}) is raw-typed; encode raw hex in commands (0x-prefixed fallback)",
            spec.name
        )),
    }
}

/// Parse a decimal integer string, tolerating a `0x`/`0X` hex prefix.
fn parse_integer(input: &str) -> Result<i64, String> {
    if let Some(hex) = input
        .strip_prefix("0x")
        .or_else(|| input.strip_prefix("0X"))
    {
        i64::from_str_radix(hex, 16).map_err(|_| format!("invalid numeric value: {input:?}"))
    } else {
        input
            .parse::<i64>()
            .map_err(|_| format!("invalid numeric value: {input:?}"))
    }
}

/// Check `value` against the type's inherent range plus the spec's
/// `min`/`max` when both are declared information we actually have.
fn check_range(epc: u8, value: i64, lo: i64, hi: i64, spec: &PropSpec) -> Result<(), String> {
    let lo = spec.min.map_or(lo, |min| lo.max(min));
    let hi = spec.max.map_or(hi, |max| hi.min(max));
    if value < lo || value > hi {
        return Err(format!(
            "value {value} out of range {lo}..={hi} for EPC 0x{epc:02x} ({})",
            spec.name
        ));
    }
    Ok(())
}

/// Parse a property-map EDT (EPCs 0x9D/0x9E/0x9F) into an ascending EPC list.
///
/// Two wire formats exist:
/// - Form 1 (`edt[0] <= 15`): `edt[0]` is the count, followed by that many
///   EPC bytes. Total length must be exactly `1 + count`.
/// - Form 2 (`edt[0] >= 16`): the following 16 bytes are a bitmap where
///   EPC `epc` (0x80..=0xFF) exists iff, with `offset = epc - 0x80`,
///   byte `offset % 16` has bit `offset / 16` set (`mask = 1 << bit`).
///   I.e. 0x80 is byte 0 bit 0, 0x81 is byte 1 bit 0 and 0x9D is byte 13
///   bit 1 (ECHONET Lite Appendix, property-map description format 2).
///   Total length must be exactly 17. EPCs are returned in ascending order.
pub fn parse_property_map(edt: &[u8]) -> Result<Vec<u8>, String> {
    let Some((&first, rest)) = edt.split_first() else {
        return Err("empty property map".to_string());
    };
    if first <= 15 {
        let count = usize::from(first);
        if rest.len() != count {
            return Err(format!(
                "property map form 1: count {count} but {} EPC bytes present",
                rest.len()
            ));
        }
        Ok(rest.to_vec())
    } else {
        if edt.len() != 17 {
            return Err(format!(
                "property map form 2: expected 17 bytes, got {}",
                edt.len()
            ));
        }
        let bitmap = &edt[1..];
        let mut epcs = Vec::new();
        for epc in 0x80u16..=0xFF {
            let offset = epc - 0x80;
            let byte = bitmap[usize::from(offset % 16)];
            let mask = 1u8 << (offset / 16);
            if byte & mask != 0 {
                epcs.push(epc as u8);
            }
        }
        Ok(epcs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decode_enum_on_off() {
        assert_eq!(decode_value(0x80, &[0x30]), Some(json!("on")));
        assert_eq!(decode_value(0x80, &[0x31]), Some(json!("off")));
        assert_eq!(decode_value(0xA0, &[0x42]), Some(json!("cool")));
    }

    #[test]
    fn decode_enum_unknown_code_is_numeric() {
        assert_eq!(decode_value(0x80, &[0x32]), Some(json!(0x32)));
    }

    #[test]
    fn decode_scalars() {
        assert_eq!(decode_value(0xA3, &[25]), Some(json!(25)));
        assert_eq!(decode_value(0xA4, &[0xFF]), Some(json!(-1)));
        assert_eq!(decode_value(0xA5, &[60]), Some(json!(60)));
    }

    #[test]
    fn decode_none_cases() {
        // Empty EDT, raw type, unknown EPC and length mismatch are all None.
        assert_eq!(decode_value(0x80, &[]), None);
        assert_eq!(decode_value(0x81, &[0x01, 0x02]), None);
        assert_eq!(decode_value(0xFF, &[0x30]), None);
        assert_eq!(decode_value(0xA3, &[0x01, 0x02]), None);
        assert_eq!(decode_value(0xA4, &[0x01, 0x02]), None);
    }

    #[test]
    fn lookup_unknown_epc_is_none() {
        assert!(lookup(0xFF).is_none());
        assert!(lookup(0x80).is_some());
        assert_eq!(lookup(0x80).map(|s| s.name), Some("operation_status"));
    }

    #[test]
    fn encode_enum_by_name_case_insensitive() {
        assert_eq!(encode_value(0x80, "on"), Ok(vec![0x30]));
        assert_eq!(encode_value(0x80, "OFF"), Ok(vec![0x31]));
        assert_eq!(encode_value(0xA0, "Cool"), Ok(vec![0x42]));
    }

    #[test]
    fn encode_enum_by_number() {
        assert_eq!(encode_value(0x80, "48"), Ok(vec![0x30]));
        assert_eq!(encode_value(0x80, "0x31"), Ok(vec![0x31]));
    }

    #[test]
    fn encode_enum_out_of_range_is_err() {
        assert!(encode_value(0x80, "256").is_err());
        assert!(encode_value(0x80, "-1").is_err());
        assert!(encode_value(0x80, "banana").is_err());
    }

    #[test]
    fn encode_u8() {
        assert_eq!(encode_value(0xA3, "25"), Ok(vec![25]));
        assert!(encode_value(0xA3, "256").is_err());
        assert!(encode_value(0xA3, "-1").is_err());
    }

    #[test]
    fn encode_i8_negative() {
        assert_eq!(encode_value(0xA4, "-1"), Ok(vec![0xFF]));
        assert_eq!(encode_value(0xA4, "-128"), Ok(vec![0x80]));
        assert_eq!(encode_value(0xA4, "127"), Ok(vec![0x7F]));
        assert!(encode_value(0xA4, "128").is_err());
        assert!(encode_value(0xA4, "-129").is_err());
    }

    #[test]
    fn encode_u16be() {
        // No shipped entry uses U16Be; exercise the branch via a synthetic
        // spec so the encoder itself is covered.
        let spec = PropSpec {
            epc: 0xC0,
            name: "synthetic_u16",
            value_type: ValueType::U16Be,
            min: None,
            max: None,
        };
        assert_eq!(encode_with_spec(&spec, "4660"), Ok(vec![0x12, 0x34]));
        assert_eq!(encode_with_spec(&spec, "0"), Ok(vec![0x00, 0x00]));
        assert_eq!(encode_with_spec(&spec, "65535"), Ok(vec![0xFF, 0xFF]));
        assert!(encode_with_spec(&spec, "65536").is_err());
        assert!(encode_with_spec(&spec, "-1").is_err());
    }

    #[test]
    fn encode_unknown_epc_is_err() {
        assert!(encode_value(0xFF, "0x30").is_err());
    }

    #[test]
    fn encode_raw_epc_is_err() {
        assert!(encode_value(0x81, "0x1234").is_err());
        assert!(encode_value(0xB0, "1").is_err());
    }

    #[test]
    fn parse_property_map_form1() {
        assert_eq!(
            parse_property_map(&[3, 0x80, 0xA0, 0xA3]),
            Ok(vec![0x80, 0xA0, 0xA3])
        );
        assert_eq!(parse_property_map(&[0]), Ok(vec![]));
        // Length must match the declared count exactly.
        assert!(parse_property_map(&[2, 0x80]).is_err());
        assert!(parse_property_map(&[1, 0x80, 0x81]).is_err());
        assert!(parse_property_map(&[]).is_err());
    }

    #[test]
    fn parse_property_map_form2_appendix_bitmap_example() {
        // Bitmap per ECHONET Lite Appendix format 2: with
        // offset = epc - 0x80, byte = offset % 16 and bit = offset / 16
        // (mask = 1 << bit). Appendix example: EPC 0x80 (byte 0 = 0x01),
        // 0x81 (byte 1 = 0x01) and 0x9D (byte 13 = 0x02).
        let mut bitmap = [0u8; 16];
        bitmap[0] = 0x01; // EPC 0x80: offset 0 -> byte 0, bit 0
        bitmap[1] = 0x01; // EPC 0x81: offset 1 -> byte 1, bit 0
        bitmap[13] = 0x02; // EPC 0x9D: offset 29 -> byte 13, bit 1
        let mut edt = vec![16u8];
        edt.extend_from_slice(&bitmap);
        assert_eq!(parse_property_map(&edt), Ok(vec![0x80, 0x81, 0x9D]));
        // Truncated / overlong form-2 maps are errors.
        assert!(parse_property_map(&edt[..16]).is_err());
        let mut long = edt.clone();
        long.push(0);
        assert!(parse_property_map(&long).is_err());
    }
}
