use std::sync::Arc;

use cairo::{Context, Format, ImageSurface};

use crate::error::{MobiError, Result};

/// Cache key identifying a specific rendered page bitmap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RenderCacheKey {
    pub doc_generation: u64,
    pub page_index: usize,
    pub width_px: u32,
    pub height_px: u32,
}

/// Rendered RGBA image payload ready to blit directly into an HTML `<canvas>`.
#[derive(Debug, Clone)]
pub struct RenderedPage {
    pub width: u32,
    pub height: u32,
    /// `[u32 width_le, u32 height_le, R, G, B, A, ...]` packed once so IPC returns zero-copy slice.
    pub packed_rgba: Arc<Vec<u8>>,
}

/// Render a Poppler page into packed `[width_le, height_le, RGBA...]` bytes.
pub fn render_page_rgba(page: &poppler::Page, scale: f64) -> Result<RenderedPage> {
    let (pt_w, pt_h) = page.size();
    let width_px = ((pt_w * scale).round() as i32).clamp(1, 8192);
    let height_px = ((pt_h * scale).round() as i32).clamp(1, 8192);

    let mut surface = ImageSurface::create(Format::ARgb32, width_px, height_px)
        .map_err(|e| MobiError::Pdf(format!("failed to create cairo surface: {e}")))?;

    {
        let ctx = Context::new(&surface)
            .map_err(|e| MobiError::Pdf(format!("failed to create cairo context: {e}")))?;
        // Paint opaque white paper background before rendering PDF content.
        ctx.set_source_rgb(1.0, 1.0, 1.0);
        ctx.paint()
            .map_err(|e| MobiError::Pdf(format!("cairo paint failed: {e}")))?;

        ctx.scale(scale, scale);
        page.render(&ctx);
    }

    surface.flush();
    let stride = surface.stride() as usize;
    let data = surface
        .data()
        .map_err(|e| MobiError::Pdf(format!("failed to lock cairo surface data: {e}")))?;

    let w = width_px as usize;
    let h = height_px as usize;
    let mut packed = vec![0u8; 8 + w * h * 4];
    packed[0..4].copy_from_slice(&(width_px as u32).to_le_bytes());
    packed[4..8].copy_from_slice(&(height_px as u32).to_le_bytes());

    // Cairo Format::ARgb32 on little-endian stores BGRA bytes in memory;
    // since paper background is opaque white, alpha is 255 and RGB needs no un-premultiplication.
    let dst_pixels = &mut packed[8..];
    for row in 0..h {
        let src_row = &data[row * stride..row * stride + w * 4];
        let dst_row = &mut dst_pixels[row * w * 4..(row + 1) * w * 4];
        let (src_chunks, _) = src_row.as_chunks::<4>();
        let (dst_chunks, _) = dst_row.as_chunks_mut::<4>();
        for (dst, src) in dst_chunks.iter_mut().zip(src_chunks.iter()) {
            *dst = [src[2], src[1], src[0], src[3]];
        }
    }

    Ok(RenderedPage {
        width: width_px as u32,
        height: height_px as u32,
        packed_rgba: Arc::new(packed),
    })
}
