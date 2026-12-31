pub mod detection;
pub mod hints;
pub mod navigation;

pub use detection::{LinkTarget, PageLinksDto, PdfLink, extract_page_links};
pub use hints::{HintInputResult, HintSession, generate_hint_labels};
pub use navigation::{open_external_url, validate_external_uri};
