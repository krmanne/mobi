pub mod annotations;
pub mod document;
pub mod outline;
pub mod renderer;

pub use annotations::{
    HighlightDto, PageTextLayout, TopDownRect, add_highlight_to_page, extract_page_text_layout,
    list_document_highlights, remove_highlight_from_page,
};
pub use document::{
    CenterOutIter, DocumentMetadata, PageSize, PdfEngine, ReloadOutcome, RenderFormat,
};
pub use outline::{
    DocumentOutline, OutlineNode, OutlineSource, detect_headings_outline, extract_outline,
    extract_native_outline_only,
};
pub use renderer::{RenderCacheKey, RenderedBmp, RenderedPage};
