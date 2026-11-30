//! Renders telco bill documents and letters.
//!
//! - [`html`]: one self-contained, accessible page, escaped by construction.
//! - [`pdf`]: one file that is both PDF/UA-1 and PDF/A-3b, byte-identical across runs.
//! - [`einvoice`]: the EN 16931 invoice of a business bill — XRechnung (UBL) for public
//!   buyers, ZUGFeRD (CII embedded in the PDF) for everyone else.
//!
//! Every renderer is a pure function of a [`telco_core::document::BillDocument`] that was
//! frozen at the seal, and HTML and PDF place the strings of one
//! [`view::PrintView`], so no two formats can disagree.

pub mod einvoice;
pub mod html;
pub mod page;
pub mod pdf;
pub mod qr;
pub mod view;

/// Why a document could not be rendered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderError {
    /// What went wrong.
    pub message: String,
    /// The e-invoice rules that failed, when validation refused.
    pub rules: Vec<String>,
}

impl RenderError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            rules: Vec::new(),
        }
    }
}

impl std::fmt::Display for RenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)?;
        if !self.rules.is_empty() {
            write!(f, " ({})", self.rules.join(", "))?;
        }
        Ok(())
    }
}

impl std::error::Error for RenderError {}
