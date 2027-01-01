use std::cell::UnsafeCell;
use std::rc::Rc;
use std::sync::Arc;

use cairo::{Context, Format, ImageSurface};

use crate::error::{MobiError, Result};

/// Pages whose full raster buffer exceeds this byte limit render in `TILE_SIZE_PX` tiles.
pub const TILED_RENDER_BYTE_THRESHOLD: usize = 12 * 1024 * 1024;
/// Edge size (in device pixels) for sliced/tiled rendering of giant or high-zoom pages.
pub const TILE_SIZE_PX: u32 = 1024;
/// Maximum allowed full-page logical pixel coordinate when tiling is enabled.
pub const MAX_RASTER_DIM_PX: u32 = 32768;

/// Sub-rectangle of a page raster buffer in device pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileRect {
    pub x_px: u32,
    pub y_px: u32,
    pub w_px: u32,
    pub h_px: u32,
}

/// Cache key identifying a specific rendered page bitmap (full page or tile).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RenderCacheKey {
    pub doc_generation: u64,
    pub page_index: usize,
    pub width_px: u32,
    pub height_px: u32,
    pub tile_x_px: u32,
    pub tile_y_px: u32,
    pub tile_w_px: u32,
    pub tile_h_px: u32,
}

impl RenderCacheKey {
    pub fn full(doc_generation: u64, page_index: usize, width_px: u32, height_px: u32) -> Self {
        Self {
            doc_generation,
            page_index,
            width_px,
            height_px,
            tile_x_px: 0,
            tile_y_px: 0,
            tile_w_px: width_px,
            tile_h_px: height_px,
        }
    }

    pub fn tiled(
        doc_generation: u64,
        page_index: usize,
        width_px: u32,
        height_px: u32,
        tile: TileRect,
    ) -> Self {
        Self {
            doc_generation,
            page_index,
            width_px,
            height_px,
            tile_x_px: tile.x_px,
            tile_y_px: tile.y_px,
            tile_w_px: tile.w_px,
            tile_h_px: tile.h_px,
        }
    }

    pub fn is_tiled(&self) -> bool {
        self.tile_w_px != self.width_px || self.tile_h_px != self.height_px
    }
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

/// Render a Poppler page region directly into a single `Vec<u8>` buffer starting at `header_len`
/// with Cairo `Format::ARgb32` (little-endian BGRA pixels, opaque white background).
fn render_cairo_region_into_buffer(
    page: &poppler::Page,
    scale: f64,
    tile_x_px: u32,
    tile_y_px: u32,
    surface_w_px: u32,
    surface_h_px: u32,
    header_len: usize,
) -> Result<(u32, u32, Vec<u8>)> {
    let width_px = surface_w_px.clamp(1, TILE_SIZE_PX.max(MAX_RASTER_DIM_PX)) as i32;
    let height_px = surface_h_px.clamp(1, TILE_SIZE_PX.max(MAX_RASTER_DIM_PX)) as i32;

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

        if tile_x_px != 0 || tile_y_px != 0 {
            ctx.translate(-(tile_x_px as f64), -(tile_y_px as f64));
        }
        ctx.scale(scale, scale);
        page.render(&ctx);
    }

    surface.finish();
    drop(surface);

    let cell = Rc::try_unwrap(buf)
        .map_err(|_| MobiError::Internal("cairo surface retained pixel buffer reference".into()))?;
    Ok((width_px as u32, height_px as u32, cell.into_inner()))
}

fn encode_bmp_header(w: u32, h: u32, mut bmp: Vec<u8>) -> RenderedBmp {
    const HEADER_LEN: usize = 64;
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

    RenderedBmp {
        width: w,
        height: h,
        bytes: Arc::new(bmp),
    }
}

/// Render a Poppler page into packed `[width_le, height_le, RGBA...]` bytes using a single buffer.
pub fn render_page_rgba(page: &poppler::Page, scale: f64) -> Result<RenderedPage> {
    let (pt_w, pt_h) = page.size();
    let target_w = ((pt_w * scale).round() as i32).clamp(1, 8192) as u32;
    let target_h = ((pt_h * scale).round() as i32).clamp(1, 8192) as u32;
    let (w, h, mut packed) =
        render_cairo_region_into_buffer(page, scale, 0, 0, target_w, target_h, 8)?;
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
    let (pt_w, pt_h) = page.size();
    let target_w = ((pt_w * scale).round() as i32).clamp(1, 8192) as u32;
    let target_h = ((pt_h * scale).round() as i32).clamp(1, 8192) as u32;
    let (w, h, bmp) =
        render_cairo_region_into_buffer(page, scale, 0, 0, target_w, target_h, HEADER_LEN)?;
    Ok(encode_bmp_header(w, h, bmp))
}

/// Render an explicit pixel-space tile of a Poppler page into a 64-byte-aligned 32-bit BMP.
pub fn render_page_bmp_tile(page: &poppler::Page, scale: f64, tile: TileRect) -> Result<RenderedBmp> {
    const HEADER_LEN: usize = 64;
    let (w, h, bmp) = render_cairo_region_into_buffer(
        page,
        scale,
        tile.x_px,
        tile.y_px,
        tile.w_px.clamp(1, TILE_SIZE_PX * 2),
        tile.h_px.clamp(1, TILE_SIZE_PX * 2),
        HEADER_LEN,
    )?;
    Ok(encode_bmp_header(w, h, bmp))
}
