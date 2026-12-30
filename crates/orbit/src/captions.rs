//! Build two narrow, antialiased caption strips for the OpenGL demo.
//! The rasterizer runs only when the rate, pause state or DPI changes.
use crate::scene::{HEIGHT, WIDTH};
use windows::{
    Win32::{
        Foundation::{COLORREF, E_FAIL, SIZE},
        Graphics::Gdi::*,
    },
    core::{Error, Result, w},
};

struct Canvas {
    dc: HDC,
    font: HFONT,
    bitmap: HBITMAP,
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: Deleting the temporary DC first deselects both owned objects.
        unsafe {
            if !self.dc.is_invalid() {
                let _ = DeleteDC(self.dc);
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap.into());
            }
            if !self.font.is_invalid() {
                let _ = DeleteObject(self.font.into());
            }
        }
    }
}

pub struct Captions {
    pub width: i32,
    pub row: i32,
    pub alpha: Vec<u8>,
}

pub fn draw(view: (i32, i32), limit: u32, paused: bool) -> Result<Captions> {
    let (w, h) = view;
    if !(1..=8192).contains(&w) || !(1..=8192).contains(&h) {
        return Err(Error::from_hresult(E_FAIL));
    }
    // Power-of-two storage also works on older WGL implementations.
    let width = (w as u32).max(4).next_power_of_two() as i32;
    let scale = h as f32 / HEIGHT;
    let row = ((24. * scale).ceil() as u32).max(4).next_power_of_two() as i32;
    let pixels = (width * 2 * row) as usize;
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -2 * row,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: GDI owns the top-down DIB storage until Canvas is dropped.
    // GdiFlush completes all writes before Rust reads the coverage mask.
    unsafe {
        let mut canvas = Canvas {
            dc: CreateCompatibleDC(None),
            font: HFONT::default(),
            bitmap: HBITMAP::default(),
        };
        let dc = canvas.dc;
        if dc.is_invalid() {
            return Err(Error::from_thread());
        }
        let mut bits = std::ptr::null_mut();
        canvas.bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
        if bits.is_null() {
            return Err(Error::from_hresult(E_FAIL));
        }
        std::ptr::write_bytes(bits.cast::<u8>(), 0, pixels * 4);
        canvas.font = CreateFontW(
            -(13. * scale).round() as i32,
            0,
            0,
            0,
            FW_SEMIBOLD.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_TT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            u32::from(DEFAULT_PITCH.0),
            w!("Segoe UI"),
        );
        if canvas.font.is_invalid()
            || SelectObject(dc, canvas.font.into()).is_invalid()
            || SelectObject(dc, canvas.bitmap.into()).is_invalid()
        {
            return Err(Error::from_hresult(E_FAIL));
        }
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0xffffff));
        let margin = (20. * w as f32 / WIDTH).round() as i32;
        let status = format!("{} FPS max", f64::from(limit) / 1000.);
        for (line, right, caption) in [
            (0, false, "ORBIT    /    OpenGL"),
            (0, true, if paused { "Paused" } else { status.as_str() }),
            (
                row,
                false,
                if paused {
                    "Space   Resume"
                } else {
                    "Space   Pause"
                },
            ),
            (row, true, "Esc   Close"),
        ] {
            let text: Vec<u16> = caption.encode_utf16().collect();
            let mut size = SIZE::default();
            GetTextExtentPoint32W(dc, &text, &mut size).ok()?;
            let x = if right { w - margin - size.cx } else { margin };
            TextOutW(dc, x, line, &text).ok()?;
        }
        GdiFlush().ok()?;
        let bytes = std::slice::from_raw_parts(bits.cast::<u8>(), pixels * 4);
        let alpha = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| pixel[1])
            .collect();
        Ok(Captions { width, row, alpha })
    }
}
