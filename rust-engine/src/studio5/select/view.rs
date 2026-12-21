//! View modes that show a mask together with the image: for Select and Mask, Color Range and
//! Focus Area.

use rayon::prelude::*;

use super::mask::mul;
use crate::rt_core::color::{Rgba8, lerp_u8};
use crate::rt_core::raster::{Mask8, Surface};

/// The view modes, in the order of [`VIEWS`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// The image with a line of black and white pixels along the edge.
    MarchingAnts,
    /// A color on the pixels that are not selected.
    Overlay,
    OnBlack,
    OnWhite,
    /// The mask as a gray image.
    BlackWhite,
    /// The other pixels are transparent. The caller draws the layers below.
    OnLayers,
}

/// The names of the view modes in JSON.
pub const VIEWS: &[&str] = &["marchingAnts", "overlay", "onBlack", "onWhite", "blackWhite", "onLayers"];
pub const ALL: [View; 6] = [View::MarchingAnts, View::Overlay, View::OnBlack, View::OnWhite, View::BlackWhite, View::OnLayers];

/// Draws the image with the mask. Both must have the same size. `color` is the color of the
/// overlay, and its alpha is the opacity of the overlay.
pub fn render(view: View, img: &Surface, m: &Mask8, color: Rgba8) -> Surface {
    let mut out = img.clone_surface();
    if (img.w, img.h) != (m.w, m.h) || img.w == 0 {
        return out;
    }
    let (w, h) = (m.w as usize, m.h as usize);
    out.data.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        for (x, c) in row.chunks_exact_mut(4).enumerate() {
            let i = y * w + x;
            let v = m.data[i];
            match view {
                View::MarchingAnts => {
                    let on = |i: usize| m.data[i] >= 128;
                    let edge = on(i)
                        && (x == 0 || y == 0 || x + 1 == w || y + 1 == h || !on(i - 1) || !on(i + 1) || !on(i - w) || !on(i + w));
                    if edge {
                        c.copy_from_slice(&if (x + y) / 4 % 2 == 0 { [0, 0, 0, 255] } else { [255; 4] });
                    }
                }
                View::Overlay => {
                    let t = mul(color.a, 255 - v);
                    for (c, k) in c[..3].iter_mut().zip([color.r, color.g, color.b]) {
                        *c = lerp_u8(*c, k, t);
                    }
                    c[3] = c[3].max(t);
                }
                View::OnBlack | View::OnWhite => {
                    let back = if view == View::OnWhite { 255 } else { 0 };
                    let t = mul(v, c[3]);
                    c[..3].iter_mut().for_each(|c| *c = lerp_u8(back, *c, t));
                    c[3] = 255;
                }
                View::BlackWhite => c.copy_from_slice(&[v, v, v, 255]),
                View::OnLayers => c[3] = mul(c[3], v),
            }
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_view_has_known_pixels() {
        let img = Surface::new(3, 1, Rgba8::new(100, 200, 40, 255));
        let m = Mask8 { w: 3, h: 1, data: vec![0, 255, 128] };
        let at = |v: View, x: u32| {
            let p = render(v, &img, &m, Rgba8::new(255, 0, 0, 128)).get_pixel(x, 0);
            [p.r, p.g, p.b, p.a]
        };
        assert_eq!((at(View::BlackWhite, 0), at(View::BlackWhite, 2)), ([0, 0, 0, 255], [128, 128, 128, 255]));
        assert_eq!((at(View::OnBlack, 0), at(View::OnBlack, 1)), ([0, 0, 0, 255], [100, 200, 40, 255]));
        assert_eq!((at(View::OnWhite, 0), at(View::OnWhite, 1)), ([255; 4], [100, 200, 40, 255]));
        assert_eq!((at(View::OnLayers, 0)[3], at(View::OnLayers, 1)[3], at(View::OnLayers, 2)[3]), (0, 255, 128));
        assert_eq!(at(View::Overlay, 1), [100, 200, 40, 255]);
        assert!(at(View::Overlay, 0)[0] > 170 && at(View::Overlay, 0)[1] < 105);
        assert_eq!(at(View::MarchingAnts, 0), [100, 200, 40, 255]);
        assert_ne!(at(View::MarchingAnts, 1), [100, 200, 40, 255]);
        assert_eq!(VIEWS.len(), ALL.len());
        // A mask of another size gives the image.
        assert_eq!(render(View::OnBlack, &img, &Mask8::new(1, 1, 0), Rgba8::black()).data, img.data);
    }
}
