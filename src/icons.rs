//! Tray icons drawn in code, so the project ships no image assets.

use tray_icon::Icon;

const SIZE: u32 = 44; // 22 pt at 2x

#[derive(Clone, Copy)]
pub enum Look {
    /// Monochrome ring, used as a macOS template image (adapts to light/dark menu bars).
    Idle,
    Recording,
    Processing,
}

pub fn icon(look: Look) -> Icon {
    let (rgb, filled) = match look {
        Look::Idle => ([0, 0, 0], false),
        Look::Recording => ([235, 64, 52], true),
        Look::Processing => ([245, 166, 35], true),
    };
    let mut rgba = vec![0u8; (SIZE * SIZE * 4) as usize];
    let c = SIZE as f32 / 2.0;
    let outer = SIZE as f32 * 0.36;
    let inner = outer - 4.0;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let d = ((x as f32 + 0.5 - c).powi(2) + (y as f32 + 0.5 - c).powi(2)).sqrt();
            // One pixel of anti-aliasing on each edge.
            let outer_a = (outer + 0.5 - d).clamp(0.0, 1.0);
            let a = if filled {
                outer_a
            } else {
                outer_a * (d - (inner - 0.5)).clamp(0.0, 1.0)
            };
            let i = ((y * SIZE + x) * 4) as usize;
            rgba[i..i + 3].copy_from_slice(&rgb);
            rgba[i + 3] = (a * 255.0) as u8;
        }
    }
    Icon::from_rgba(rgba, SIZE, SIZE).expect("valid icon")
}
