//! OCR (Optical Character Recognition)
//!
//! Nothing here can read text yet, so nothing is stored and every request is refused. Versions
//! up to 3.20 stored a placeholder with the name of the file instead, which then came up in
//! searches as if it were the text of the picture.
//!
//! Whoever adds an engine keeps the text in `content_identities.text_content`, gives
//! `SidecarRecipe::for_kind` a recipe and `media::formats` the files that the engine reads. The
//! interface offers what `media.formats` lists.

pub mod action;

pub use action::{ExtractTextAction, ExtractTextInput, ExtractTextOutput};

/// Why a request for text is refused.
pub(crate) const NO_ENGINE: &str = "WingDrive cannot read text in pictures yet: OCR has no engine";

/// Whether this is what versions up to 3.20 stored instead of the text of a picture.
///
/// A migration deleted it here. A paired device that was not updated yet still sends it.
pub(crate) fn is_placeholder(text: &str) -> bool {
	text.starts_with("[OCR placeholder - ") && text.ends_with(']')
}
