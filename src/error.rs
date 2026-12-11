//! Application error type: kind + detail (+ optional structured context),
//! mapped to process exit codes in exactly one place.

use std::fmt;

use crate::output::{ErrorBody, ErrorEnvelope};

/// Error category. The string form goes into the stderr error JSON `kind`
/// field; the exit code is decided solely by [`ErrKind::exit_code`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrKind {
    /// Input detected as invalid by enl itself (parse / usage). Exit 1.
    Usage,
    /// Argument error reported by the CLI parser (clap). Exit 2.
    Argument,
    /// No response within the collection window. Exit 3.
    Timeout,
    /// The device rejected the request (SNA). Exit 4.
    DeviceRejected,
    /// Network / bind / lock failure. Exit 5.
    Network,
}

impl ErrKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ErrKind::Usage => "usage",
            ErrKind::Argument => "argument",
            ErrKind::Timeout => "timeout",
            ErrKind::DeviceRejected => "device_rejected",
            ErrKind::Network => "network",
        }
    }

    pub fn exit_code(self) -> i32 {
        match self {
            ErrKind::Usage => 1,
            ErrKind::Argument => 2,
            ErrKind::Timeout => 3,
            ErrKind::DeviceRejected => 4,
            ErrKind::Network => 5,
        }
    }
}

/// The single error type returned by commands.
#[derive(Debug, Clone, PartialEq)]
pub struct AppError {
    kind: ErrKind,
    detail: String,
    context: Option<serde_json::Value>,
}

impl AppError {
    pub fn new(kind: ErrKind, detail: impl Into<String>) -> Self {
        AppError {
            kind,
            detail: detail.into(),
            context: None,
        }
    }

    pub fn with_context(mut self, context: serde_json::Value) -> Self {
        self.context = Some(context);
        self
    }

    pub fn kind(&self) -> ErrKind {
        self.kind
    }

    pub fn detail(&self) -> &str {
        &self.detail
    }

    pub fn context(&self) -> Option<&serde_json::Value> {
        self.context.as_ref()
    }

    pub fn exit_code(&self) -> i32 {
        self.kind.exit_code()
    }

    pub fn to_envelope(&self) -> ErrorEnvelope {
        ErrorEnvelope {
            error: ErrorBody {
                kind: self.kind.as_str().to_string(),
                detail: self.detail.clone(),
                context: self.context.clone(),
            },
        }
    }

    pub fn usage(detail: impl Into<String>) -> Self {
        Self::new(ErrKind::Usage, detail)
    }

    pub fn timeout(detail: impl Into<String>) -> Self {
        Self::new(ErrKind::Timeout, detail)
    }

    pub fn network(detail: impl Into<String>) -> Self {
        Self::new(ErrKind::Network, detail)
    }

    pub fn device_rejected(detail: impl Into<String>) -> Self {
        Self::new(ErrKind::DeviceRejected, detail)
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind.as_str(), self.detail)
    }
}

impl std::error::Error for AppError {}

impl From<std::io::Error> for AppError {
    fn from(error: std::io::Error) -> Self {
        Self::new(ErrKind::Network, error.to_string())
    }
}

impl From<crate::codec::CodecError> for AppError {
    fn from(error: crate::codec::CodecError) -> Self {
        Self::new(ErrKind::Usage, error.to_string())
    }
}

pub type AppResult<T> = Result<T, AppError>;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn err_kind_str_and_exit_code_mapping() {
        let cases = [
            (ErrKind::Usage, "usage", 1),
            (ErrKind::Argument, "argument", 2),
            (ErrKind::Timeout, "timeout", 3),
            (ErrKind::DeviceRejected, "device_rejected", 4),
            (ErrKind::Network, "network", 5),
        ];
        for (kind, name, code) in cases {
            assert_eq!(kind.as_str(), name);
            assert_eq!(kind.exit_code(), code);
            assert_eq!(AppError::new(kind, "x").exit_code(), code);
        }
    }

    #[test]
    fn envelope_without_context_omits_context_key() {
        let err = AppError::timeout("no response");
        let value = serde_json::to_value(err.to_envelope()).unwrap();
        assert_eq!(
            value,
            json!({"error": {"kind": "timeout", "detail": "no response"}})
        );
        assert!(value["error"].get("context").is_none());
    }

    #[test]
    fn envelope_with_context_includes_context() {
        let err = AppError::device_rejected("SNA").with_context(json!({"80": null}));
        assert_eq!(err.context(), Some(&json!({"80": null})));
        let value = serde_json::to_value(err.to_envelope()).unwrap();
        assert_eq!(
            value,
            json!({
                "error": {
                    "kind": "device_rejected",
                    "detail": "SNA",
                    "context": {"80": null}
                }
            })
        );
    }

    #[test]
    fn display_is_kind_colon_detail() {
        assert_eq!(AppError::usage("bad eoj").to_string(), "usage: bad eoj");
        assert_eq!(AppError::network("bind failed").kind(), ErrKind::Network);
        assert_eq!(
            AppError::device_rejected("sna").kind(),
            ErrKind::DeviceRejected
        );
        assert_eq!(AppError::timeout("t").kind(), ErrKind::Timeout);
    }

    #[test]
    fn io_error_maps_to_network() {
        let err: AppError =
            std::io::Error::new(std::io::ErrorKind::PermissionDenied, "boom").into();
        assert_eq!(err.kind(), ErrKind::Network);
        assert_eq!(err.exit_code(), 5);
        assert_eq!(err.detail(), "boom");
    }
}
