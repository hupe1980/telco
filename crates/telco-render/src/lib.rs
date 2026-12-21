//! Renders telco's letters and call itemisations.
//!
//! - [`html`]: one self-contained, accessible page, escaped by construction.
//! - [`pdf`]: one file that is both PDF/UA-1 and PDF/A-3b, byte-identical across runs.
//! - [`qr`]: a QR code as SVG.
//!
//! HTML and PDF place the strings of one [`view::LetterView`], so they cannot disagree.
//! The invoice itself is the account system's.

pub mod html;
pub mod pdf;
pub mod qr;
pub mod view;

/// Why a document could not be rendered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderError {
    /// What went wrong.
    pub message: String,
}

impl RenderError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for RenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RenderError {}
