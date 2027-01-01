pub mod annotations;
pub mod document;
pub mod outline;
pub mod renderer;
pub mod search_index;

pub use annotations::{
    HighlightDto, PageTextLayout, TopDownRect, add_highlight_to_page, extract_page_text_layout,
    list_document_highlights, remove_highlight_from_page,
};
pub use document::{
    CenterOutIter, DEFERRED_SHA256_THRESHOLD_BYTES, DocumentFileStamp, DocumentMetadata,
    LAZY_SCAN_PAGE_THRESHOLD, PageSize, PdfEngine, ReloadOutcome, RenderFormat,
};
pub use outline::{
    DocumentOutline, OutlineNode, OutlineSource, detect_headings_outline, extract_outline,
    extract_native_outline_only,
};
pub use renderer::{
    RenderCacheKey, RenderedBmp, RenderedPage, TILE_SIZE_PX, TILED_RENDER_BYTE_THRESHOLD, TileRect,
};
pub use search_index::{FlatTextIndex, SearchMatch, normalize_page_text};
