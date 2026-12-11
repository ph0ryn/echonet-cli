//! stdout (and stderr error) JSON output types.
//!
//! Every JSON document enl emits is one of the `Serialize` structs here,
//! and the JSON Schema served by `enl schema` is generated from these same
//! types via schemars — never hand-written.

use std::net::Ipv4Addr;

use schemars::JsonSchema;
use serde::Serialize;

use crate::spec::{PropSpec, ValueType};

/// `{"error": {...}}` body written to stderr on failure.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct ErrorBody {
    pub kind: String,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct ErrorEnvelope {
    pub error: ErrorBody,
}

/// One property of a frame. `edt_hex` always carries the raw bytes
/// losslessly; `value` is present only when the dictionary decoded them
/// (and the EDT is non-empty).
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct PropertyOutput {
    pub epc: String,
    pub edt_hex: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<serde_json::Value>,
}

impl PropertyOutput {
    pub fn new(epc: u8, edt: &[u8], value: Option<serde_json::Value>) -> Self {
        PropertyOutput {
            epc: crate::codec::format_epc(epc),
            edt_hex: crate::codec::to_hex(edt),
            value,
        }
    }
}

/// A decoded frame as emitted by `listen` (one NDJSON line per frame) and
/// nested inside `raw`.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct FrameOutput {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub src_ip: Option<String>,
    pub ehd1: String,
    pub ehd2: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tid: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seoj: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deoj: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub esv: Option<String>,
    pub properties: Vec<PropertyOutput>,
}

impl FrameOutput {
    pub fn from_frame(frame: &crate::codec::Frame, src_ip: Option<Ipv4Addr>) -> Self {
        FrameOutput {
            src_ip: src_ip.map(|ip| ip.to_string()),
            ehd1: crate::codec::format_epc(frame.ehd1),
            ehd2: crate::codec::format_epc(frame.ehd2),
            tid: frame.tid(),
            seoj: frame.seoj().map(crate::codec::format_eoj),
            deoj: frame.deoj().map(crate::codec::format_eoj),
            esv: frame.esv().map(crate::codec::format_esv),
            properties: frame
                .properties()
                .iter()
                .map(|prop| {
                    let value = if prop.edt.is_empty() {
                        None
                    } else {
                        crate::spec::decode_value(prop.epc, &prop.edt)
                    };
                    PropertyOutput::new(prop.epc, &prop.edt, value)
                })
                .collect(),
        }
    }
}

/// `raw` output: the decoded frame plus the complete wire bytes as hex.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct RawOutput {
    #[serde(flatten)]
    pub frame: FrameOutput,
    pub frame_hex: String,
}

impl RawOutput {
    pub fn new(frame: FrameOutput, raw: &[u8]) -> Self {
        RawOutput {
            frame,
            frame_hex: crate::codec::to_hex(raw),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct DiscoverNode {
    pub ip: String,
    pub instances: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct DiscoverOutput {
    pub nodes: Vec<DiscoverNode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct GetOutput {
    pub ip: String,
    pub eoj: String,
    pub esv: String,
    pub properties: Vec<PropertyOutput>,
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct SetOutput {
    pub ip: String,
    pub eoj: String,
    pub esv: String,
    pub properties: Vec<PropertyOutput>,
}

/// Dictionary information about one EPC, as emitted by `describe`.
/// Fields are omitted when the dictionary does not know them.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct PropInfo {
    pub epc: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed: Option<serde_json::Value>,
}

impl PropInfo {
    pub fn from_spec(spec: &PropSpec) -> Self {
        let (value_type, allowed) = match spec.value_type {
            ValueType::Enum(candidates) => (
                "enum",
                Some(serde_json::Value::Array(
                    candidates
                        .iter()
                        .map(|(name, code)| serde_json::json!({"name": name, "code": code}))
                        .collect(),
                )),
            ),
            ValueType::U8 => ("u8", range_allowed(spec)),
            ValueType::I8 => ("i8", range_allowed(spec)),
            ValueType::U16Be => ("u16be", range_allowed(spec)),
            ValueType::Raw => ("raw", None),
        };
        PropInfo {
            epc: crate::codec::format_epc(spec.epc),
            name: Some(spec.name.to_string()),
            value_type: Some(value_type.to_string()),
            allowed,
        }
    }
}

/// `{"min": .., "max": ..}` when (and only when) both bounds are known.
fn range_allowed(spec: &PropSpec) -> Option<serde_json::Value> {
    match (spec.min, spec.max) {
        (Some(min), Some(max)) => Some(serde_json::json!({"min": min, "max": max})),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct DescribeOutput {
    pub ip: String,
    pub eoj: String,
    pub announce: Vec<PropInfo>,
    pub settable: Vec<PropInfo>,
    pub gettable: Vec<PropInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct SchemaTargetsOutput {
    pub targets: Vec<String>,
}

/// All targets accepted by `enl schema <target>`.
pub const SCHEMA_TARGETS: &[&str] = &[
    "discover", "get", "set", "describe", "raw", "listen", "schema", "error",
];

const DRAFT_2020_12: &str = "https://json-schema.org/draft/2020-12/schema";

fn schema_value<T: JsonSchema>() -> serde_json::Value {
    let mut value = schemars::schema_for!(T).to_value();
    // The schema contract is draft 2020-12 regardless of schemars defaults.
    if let serde_json::Value::Object(map) = &mut value {
        map.insert(
            "$schema".to_string(),
            serde_json::Value::String(DRAFT_2020_12.to_string()),
        );
    }
    value
}

/// JSON Schema (draft 2020-12) for a `SCHEMA_TARGETS` entry, generated from
/// the corresponding output type. Unknown targets yield `None`.
pub fn schema_for(target: &str) -> Option<serde_json::Value> {
    match target {
        "discover" => Some(schema_value::<DiscoverOutput>()),
        "get" => Some(schema_value::<GetOutput>()),
        "set" => Some(schema_value::<SetOutput>()),
        "describe" => Some(schema_value::<DescribeOutput>()),
        "raw" => Some(schema_value::<RawOutput>()),
        "listen" => Some(schema_value::<FrameOutput>()),
        "schema" => Some(schema_value::<SchemaTargetsOutput>()),
        "error" => Some(schema_value::<ErrorEnvelope>()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn schema_targets_constant_matches_expected_list() {
        assert_eq!(
            SCHEMA_TARGETS,
            &["discover", "get", "set", "describe", "raw", "listen", "schema", "error"]
        );
    }

    #[test]
    fn schema_for_every_target_is_draft_2020_12() {
        for target in SCHEMA_TARGETS {
            let schema =
                schema_for(target).unwrap_or_else(|| panic!("schema_for({target:?}) must be Some"));
            assert_eq!(
                schema.get("$schema"),
                Some(&json!("https://json-schema.org/draft/2020-12/schema")),
                "target {target}"
            );
            assert!(
                schema.is_object(),
                "target {target} schema must be an object"
            );
        }
        assert!(schema_for("nope").is_none());
        assert!(schema_for("").is_none());
    }

    #[test]
    fn property_output_empty_edt_omits_value_key() {
        let out = PropertyOutput::new(0x80, &[], None);
        assert_eq!(out.epc, "80");
        assert_eq!(out.edt_hex, "");
        let value = serde_json::to_value(&out).unwrap();
        assert_eq!(value, json!({"epc": "80", "edt_hex": ""}));
        assert!(value.get("value").is_none());
    }

    #[test]
    fn property_output_with_value_serializes_value() {
        let out = PropertyOutput::new(0x80, &[0x30], Some(json!("on")));
        let value = serde_json::to_value(&out).unwrap();
        assert_eq!(value, json!({"epc": "80", "edt_hex": "30", "value": "on"}));
    }

    #[test]
    fn frame_output_from_frame_decodes_operation_status_on() {
        let frame = crate::codec::Frame::standard(
            0x1234,
            [0x01, 0x30, 0x01],
            [0x05, 0xFF, 0x01],
            crate::codec::Esv::GET_RES,
            vec![crate::codec::Property {
                epc: 0x80,
                edt: vec![0x30],
            }],
        );
        let out = FrameOutput::from_frame(&frame, Some(Ipv4Addr::new(192, 168, 0, 10)));
        assert_eq!(out.src_ip.as_deref(), Some("192.168.0.10"));
        assert_eq!(out.ehd1, "10");
        assert_eq!(out.ehd2, "81");
        assert_eq!(out.tid, Some(0x1234));
        assert_eq!(out.seoj.as_deref(), Some("013001"));
        assert_eq!(out.deoj.as_deref(), Some("05ff01"));
        assert_eq!(out.esv.as_deref(), Some("72"));
        assert_eq!(out.properties.len(), 1);
        assert_eq!(out.properties[0].epc, "80");
        assert_eq!(out.properties[0].edt_hex, "30");
        assert_eq!(out.properties[0].value, Some(json!("on")));
    }

    #[test]
    fn frame_output_empty_edt_property_has_no_value() {
        let frame = crate::codec::Frame::standard(
            1,
            [0x01, 0x30, 0x01],
            [0x05, 0xFF, 0x01],
            crate::codec::Esv::SET_RES,
            vec![crate::codec::Property {
                epc: 0x80,
                edt: Vec::new(),
            }],
        );
        let out = FrameOutput::from_frame(&frame, None);
        assert_eq!(out.properties[0].value, None);
        assert_eq!(out.properties[0].edt_hex, "");
        // Serialization must not contain a "value" key for this property.
        let value = serde_json::to_value(&out.properties[0]).unwrap();
        assert!(value.get("value").is_none());
    }

    #[test]
    fn prop_info_from_spec_enum_and_range() {
        let spec = crate::spec::lookup(0x80).unwrap();
        let info = PropInfo::from_spec(spec);
        assert_eq!(info.epc, "80");
        assert_eq!(info.name.as_deref(), Some("operation_status"));
        assert_eq!(info.value_type.as_deref(), Some("enum"));
        assert_eq!(
            info.allowed,
            Some(json!([
                {"name": "on", "code": 0x30},
                {"name": "off", "code": 0x31}
            ]))
        );

        // Range is emitted only when both bounds exist.
        let ranged = PropSpec {
            epc: 0xA3,
            name: "temperature_setting",
            value_type: ValueType::U8,
            min: Some(16),
            max: Some(30),
        };
        let info = PropInfo::from_spec(&ranged);
        assert_eq!(info.allowed, Some(json!({"min": 16, "max": 30})));

        let raw = crate::spec::lookup(0x81).unwrap();
        let info = PropInfo::from_spec(raw);
        assert_eq!(info.value_type.as_deref(), Some("raw"));
        assert_eq!(info.allowed, None);
    }

    #[test]
    fn raw_output_flattens_frame_and_adds_frame_hex() {
        let frame = crate::codec::Frame::standard(
            7,
            [0x01, 0x30, 0x01],
            [0x05, 0xFF, 0x01],
            crate::codec::Esv::GET_RES,
            Vec::new(),
        );
        let out = RawOutput::new(FrameOutput::from_frame(&frame, None), &[0x10, 0x81, 0x00]);
        assert_eq!(out.frame_hex, "108100");
        let value = serde_json::to_value(&out).unwrap();
        assert_eq!(value["frame_hex"], json!("108100"));
        assert_eq!(value["ehd1"], json!("10"));
        assert!(value.get("frame").is_none());
    }
}
