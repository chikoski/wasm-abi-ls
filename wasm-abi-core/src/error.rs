use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Machine-readable parse error category aligned with fixture expectations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParseErrorKind {
    InvalidMagic,
    UnexpectedEof,
    Malformed,
}

impl ParseErrorKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::InvalidMagic => "invalid_magic",
            Self::UnexpectedEof => "unexpected_eof",
            Self::Malformed => "malformed",
        }
    }
}

impl std::fmt::Display for ParseErrorKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Top-level error type for `wasm-abi-core`.
#[derive(Debug, Error)]
pub enum AbiError {
    #[error("invalid WebAssembly magic number at offset {offset}")]
    InvalidMagic { offset: usize },

    #[error("unexpected end of WebAssembly input at offset {offset}: {message}")]
    UnexpectedEof { offset: usize, message: String },

    #[error("malformed WebAssembly binary at offset {offset}: {message}")]
    Malformed { offset: usize, message: String },

    #[error("I/O error reading '{path}': {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

impl AbiError {
    /// Returns the structured parse error category if this error is a Wasm parse failure.
    pub fn parse_error_kind(&self) -> Option<ParseErrorKind> {
        match self {
            Self::InvalidMagic { .. } => Some(ParseErrorKind::InvalidMagic),
            Self::UnexpectedEof { .. } => Some(ParseErrorKind::UnexpectedEof),
            Self::Malformed { .. } => Some(ParseErrorKind::Malformed),
            Self::Io { .. } => None,
        }
    }

    /// Returns true if this error originated from filesystem I/O.
    pub fn is_io(&self) -> bool {
        matches!(self, Self::Io { .. })
    }

    /// Classifies a `wasmparser::BinaryReaderError` into `InvalidMagic`, `UnexpectedEof`, or `Malformed`.
    pub fn from_wasmparser(err: wasmparser::BinaryReaderError) -> Self {
        let offset = usize::try_from(err.offset()).unwrap_or(usize::MAX);
        let message = err.message().to_string();
        let lower = message.to_ascii_lowercase();
        if lower.contains("magic number") || lower.contains("bad magic") {
            Self::InvalidMagic { offset }
        } else if lower.contains("unexpected end")
            || lower.contains("unexpected eof")
            || lower.contains("not enough bytes")
        {
            Self::UnexpectedEof { offset, message }
        } else {
            Self::Malformed { offset, message }
        }
    }
}
