use std::cell::UnsafeCell;
use std::rc::Rc;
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

/// Rendered RGBA image payload (`[u32 width_le, u32 height_le, R, G, B, A, ...]`).
#[derive(Debug, Clone)]
pub struct RenderedPage {
    pub width: u32,
    pub height: u32,
    pub packed_rgba: Arc<Vec<u8>>,
}

/// Rendered top-down 32-bit BMP payload ready for zero-copy WebView `<img>` decoding.
#[derive(Debug, Clone)]
pub struct RenderedBmp {
    pub width: u32,
    pub height: u32,
    pub bytes: Arc<Vec<u8>>,
}

struct OffsetPixelSlice {
    buf: Rc<UnsafeCell<Vec<u8>>>,
    offset: usize,
}

impl AsMut<[u8]> for OffsetPixelSlice {
    fn as_mut(&mut self) -> &mut [u8] {
        // SAFETY: While the ImageSurface owns OffsetPixelSlice, no other code reads or writes
        // through `self.buf` until the Context and ImageSurface are dropped.
        let vec_ref: &mut Vec<u8> = unsafe { &mut *self.buf.get() };
        &mut vec_ref[self.offset..]
    }
}

/// Render a Poppler page directly into a single `Vec<u8>` buffer starting at `header_len`
/// with Cairo `Format::ARgb32` (little-endian BGRA pixels, opaque white background).
fn render_cairo_into_buffer(
    page: &poppler::Page,
    scale: f64,
    header_len: usize,
) -> Result<(u32, u32, Vec<u8>)> {
    let (pt_w, pt_h) = page.size();
    let width_px = ((pt_w * scale).round() as i32).clamp(1, 8192);
    let height_px = ((pt_h * scale).round() as i32).clamp(1, 8192);

    let stride = Format::ARgb32
        .stride_for_width(width_px as u32)
        .map_err(|e| MobiError::Pdf(format!("invalid cairo stride: {e}")))?;
    let expected_stride = width_px * 4;
    if stride != expected_stride {
        return Err(MobiError::Pdf(format!(
            "unexpected cairo ARgb32 stride {stride} != {expected_stride}"
        )));
    }

    let pixel_bytes = (stride as usize) * (height_px as usize);
    let buf = Rc::new(UnsafeCell::new(vec![0u8; header_len + pixel_bytes]));

    let surface = ImageSurface::create_for_data(
        OffsetPixelSlice {
            buf: Rc::clone(&buf),
            offset: header_len,
        },
        Format::ARgb32,
        width_px,
        height_px,
        stride,
    )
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

    surface.finish();
    drop(surface);

    let cell = Rc::try_unwrap(buf)
        .map_err(|_| MobiError::Internal("cairo surface retained pixel buffer reference".into()))?;
    Ok((width_px as u32, height_px as u32, cell.into_inner()))
}

/// Render a Poppler page into packed `[width_le, height_le, RGBA...]` bytes using a single buffer.
pub fn render_page_rgba(page: &poppler::Page, scale: f64) -> Result<RenderedPage> {
    let (w, h, mut packed) = render_cairo_into_buffer(page, scale, 8)?;
    packed[0..4].copy_from_slice(&w.to_le_bytes());
    packed[4..8].copy_from_slice(&h.to_le_bytes());

    // Convert Cairo ARgb32 little-endian [B, G, R, A] -> [R, G, B, A] in-place.
    let (chunks, _) = packed[8..].as_chunks_mut::<4>();
    for px in chunks {
        let v = u32::from_le_bytes(*px);
        let swapped = (v & 0xFF00_FF00) | ((v & 0x00FF_0000) >> 16) | ((v & 0x0000_00FF) << 16);
        *px = swapped.to_le_bytes();
    }

    Ok(RenderedPage {
        width: w,
        height: h,
        packed_rgba: Arc::new(packed),
    })
}

/// Render a Poppler page into a 64-byte-aligned top-down 32-bit BMP with zero pixel swizzle.
pub fn render_page_bmp(page: &poppler::Page, scale: f64) -> Result<RenderedBmp> {
    const HEADER_LEN: usize = 64;
    let (w, h, mut bmp) = render_cairo_into_buffer(page, scale, HEADER_LEN)?;

    let pixel_bytes = w * h * 4;
    let file_size = (HEADER_LEN as u32) + pixel_bytes;

    // BITMAPFILEHEADER (14 bytes)
    bmp[0..2].copy_from_slice(b"BM");
    bmp[2..6].copy_from_slice(&file_size.to_le_bytes());
    bmp[6..10].copy_from_slice(&0u32.to_le_bytes());
    bmp[10..14].copy_from_slice(&(HEADER_LEN as u32).to_le_bytes());

    // BITMAPINFOHEADER (40 bytes); negative height encodes top-down scanlines matching Cairo.
    bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
    bmp[18..22].copy_from_slice(&(w as i32).to_le_bytes());
    bmp[22..26].copy_from_slice(&(-(h as i32)).to_le_bytes());
    bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
    bmp[28..30].copy_from_slice(&32u16.to_le_bytes());
    bmp[30..34].copy_from_slice(&0u32.to_le_bytes());
    bmp[34..38].copy_from_slice(&pixel_bytes.to_le_bytes());
    bmp[38..42].copy_from_slice(&0i32.to_le_bytes());
    bmp[42..46].copy_from_slice(&0i32.to_le_bytes());
    bmp[46..50].copy_from_slice(&0u32.to_le_bytes());
    bmp[50..54].copy_from_slice(&0u32.to_le_bytes());

    Ok(RenderedBmp {
        width: w,
        height: h,
        bytes: Arc::new(bmp),
    })
}
