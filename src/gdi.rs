//! Pequenos utilitários sobre a GDI do Windows.

use std::ffi::c_void;

use windows::core::{Result, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;

/// Converte 0xRRGGBB para o formato da GDI (0xBBGGRR).
pub fn color(rgb: u32) -> COLORREF {
    COLORREF((rgb & 0xFF) << 16 | (rgb & 0xFF00) | (rgb >> 16 & 0xFF))
}

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub fn instance() -> HINSTANCE {
    unsafe { GetModuleHandleW(PCWSTR::null()) }.unwrap_or_default().into()
}

fn bitmap_info(width: i32, height: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // negativo: primeira linha no topo
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Imagem BGRA em memória na qual o Windows e o nosso código podem desenhar.
pub struct Canvas {
    pub dc: HDC,
    pub width: i32,
    pub height: i32,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u32,
}

impl Canvas {
    pub fn new(width: i32, height: i32) -> Result<Canvas> {
        let (width, height) = (width.max(1), height.max(1));
        unsafe {
            let mut bits: *mut c_void = std::ptr::null_mut();
            let info = bitmap_info(width, height);
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let dc = CreateCompatibleDC(None);
            let previous = SelectObject(dc, bitmap.into());
            Ok(Canvas { dc, width, height, bitmap, previous, bits: bits.cast() })
        }
    }

    pub fn pixels(&mut self) -> &mut [u32] {
        unsafe {
            // Garante que a GDI terminou de desenhar antes de mexermos na memória.
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, (self.width * self.height) as usize)
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Fonte Segoe UI com `size` em pixels físicos.
pub fn font(size: f32, weight: i32) -> HFONT {
    let mut logfont = LOGFONTW {
        lfHeight: -(size.round() as i32),
        lfWeight: weight,
        lfQuality: CLEARTYPE_QUALITY,
        ..Default::default()
    };
    let name: Vec<u16> = "Segoe UI".encode_utf16().collect();
    logfont.lfFaceName[..name.len()].copy_from_slice(&name);
    unsafe { CreateFontIndirectW(&logfont) }
}

pub fn draw_text(dc: HDC, text: &str, font: HFONT, rgb: u32, mut rect: RECT, format: DRAW_TEXT_FORMAT) {
    let mut text: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let previous = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, color(rgb));
        DrawTextW(dc, &mut text, &mut rect, format | DT_NOPREFIX);
        SelectObject(dc, previous);
    }
}

fn mix(from: u32, to: u32, amount: f32) -> u32 {
    [16, 8, 0].iter().fold(0, |out, shift| {
        let (a, b) = ((from >> shift & 0xFF) as f32, (to >> shift & 0xFF) as f32);
        out | ((a + (b - a) * amount).round() as u32) << shift
    })
}

/// Retângulo de cantos arredondados com borda de 1px, suavizado (a GDI não suaviza).
pub fn round_rect(dc: HDC, rect: RECT, radius: f32, background: u32, fill: u32, border: u32, line: f32) {
    let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
    if width <= 0 || height <= 0 {
        return;
    }
    let (half_w, half_h) = (width as f32 / 2.0, height as f32 / 2.0);
    let mut pixels = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        for x in 0..width {
            // Distância até a borda externa (positiva do lado de dentro).
            let dx = (x as f32 + 0.5 - half_w).abs() - (half_w - radius);
            let dy = (y as f32 + 0.5 - half_h).abs() - (half_h - radius);
            let inside = radius - dx.max(0.0).hypot(dy.max(0.0)) - dx.max(dy).min(0.0);
            let shape = mix(border, fill, (inside - line + 0.5).clamp(0.0, 1.0));
            pixels.push(mix(background, shape, (inside + 0.5).clamp(0.0, 1.0)));
        }
    }
    unsafe {
        SetDIBitsToDevice(
            dc, rect.left, rect.top, width as u32, height as u32, 0, 0, 0, height as u32,
            pixels.as_ptr().cast(), &bitmap_info(width, height), DIB_RGB_COLORS,
        );
    }
}
