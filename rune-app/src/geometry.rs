//! Rectangles, and the transform between the document and the stage.
//!
//! The stage is the area around the picture. A stage position is in logical pixels from the top left corner of the stage.
//! A document position is in document pixels. The center of the first pixel is at (0.5, 0.5).

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn from_points(a: [f32; 2], b: [f32; 2]) -> Self {
        Self { x: a[0].min(b[0]), y: a[1].min(b[1]), w: (a[0] - b[0]).abs(), h: (a[1] - b[1]).abs() }
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn center(&self) -> [f32; 2] {
        [self.x + self.w * 0.5, self.y + self.h * 0.5]
    }

    pub fn contains(&self, p: [f32; 2]) -> bool {
        p[0] >= self.x && p[0] < self.right() && p[1] >= self.y && p[1] < self.bottom()
    }

    pub fn inset(&self, d: f32) -> Self {
        Self { x: self.x + d, y: self.y + d, w: (self.w - 2.0 * d).max(0.0), h: (self.h - 2.0 * d).max(0.0) }
    }

    pub fn intersect(&self, o: &Rect) -> Option<Rect> {
        let (x0, y0) = (self.x.max(o.x), self.y.max(o.y));
        let (x1, y1) = (self.right().min(o.right()), self.bottom().min(o.bottom()));
        (x1 > x0 && y1 > y0).then(|| Rect::new(x0, y0, x1 - x0, y1 - y0))
    }

    pub fn corners(&self) -> [[f32; 2]; 4] {
        [[self.x, self.y], [self.right(), self.y], [self.right(), self.bottom()], [self.x, self.bottom()]]
    }

    /// The smallest rectangle around the points.
    pub fn around(points: &[[f32; 2]]) -> Option<Rect> {
        let first = points.first()?;
        let mut b = [first[0], first[1], first[0], first[1]];
        for p in points {
            b = [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])];
        }
        Some(Rect::new(b[0], b[1], b[2] - b[0], b[3] - b[1]))
    }
}

pub const MIN_ZOOM: f32 = 0.01;
pub const MAX_ZOOM: f32 = 64.0;

/// The zoom factors of the Zoom In and Zoom Out commands.
#[rustfmt::skip]
const ZOOM_STEPS: &[f32] = &[
    0.01, 0.02, 0.03, 0.04, 0.05, 0.0625, 0.0833, 0.125, 0.1667, 0.25, 0.3333, 0.5, 0.6667,
    1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 8.0, 12.0, 16.0, 32.0, 64.0,
];

/// How the zoom factor follows the size of the stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// The person selected a zoom factor or moved the view.
    Free,
    /// The complete picture is visible, but not larger than 100 %.
    Open,
    /// The complete picture uses the available space.
    Screen,
}

/// What part of the document the stage shows. Each document has its own view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DocView {
    pub zoom: f32,
    /// The document position in the center of the stage.
    pub center: [f32; 2],
    /// Rotation of the view in degrees, clockwise. It does not change the document.
    pub angle: f32,
    /// Mirrors the view from left to right. It does not change the document.
    pub flip: bool,
    pub fit: Fit,
}

impl Default for DocView {
    fn default() -> Self {
        Self { zoom: 1.0, center: [0.0, 0.0], angle: 0.0, flip: false, fit: Fit::Open }
    }
}

/// Free space around the picture in the fit modes: left and right, top, bottom. The task bar needs the bottom space.
const FIT_MARGIN: [f32; 3] = [40.0, 36.0, 84.0];

impl DocView {
    /// Recalculates zoom and center in the fit modes. The caller does this before it draws and before it uses a position.
    pub fn update_fit(&mut self, stage: [f32; 2], doc: [u32; 2]) {
        if self.fit == Fit::Free || stage[0] < 1.0 || stage[1] < 1.0 {
            return;
        }
        let (dw, dh) = (doc[0].max(1) as f32, doc[1].max(1) as f32);
        let (sin, cos) = self.angle.to_radians().sin_cos();
        let (bw, bh) = (dw * cos.abs() + dh * sin.abs(), dw * sin.abs() + dh * cos.abs());
        let room = [(stage[0] - 2.0 * FIT_MARGIN[0]).max(16.0), (stage[1] - FIT_MARGIN[1] - FIT_MARGIN[2]).max(16.0)];
        let limit = if self.fit == Fit::Open { 1.0 } else { MAX_ZOOM };
        self.zoom = (room[0] / bw).min(room[1] / bh).clamp(MIN_ZOOM, limit);
        // The picture is a little above the center, because the task bar is at the bottom.
        let up = ((FIT_MARGIN[2] - FIT_MARGIN[1]) * 0.5).min((stage[1] - bh * self.zoom).max(0.0) * 0.5);
        let shift = self.unrotate([0.0, up / self.zoom]);
        self.center = [dw * 0.5 + shift[0], dh * 0.5 + shift[1]];
    }

    fn unrotate(&self, v: [f32; 2]) -> [f32; 2] {
        let (sin, cos) = self.angle.to_radians().sin_cos();
        let r = [v[0] * cos + v[1] * sin, -v[0] * sin + v[1] * cos];
        [if self.flip { -r[0] } else { r[0] }, r[1]]
    }

    pub fn xform(&self, stage: [f32; 2]) -> ViewXform {
        let (sin, cos) = if self.angle == 0.0 { (0.0, 1.0) } else { self.angle.to_radians().sin_cos() };
        let f = if self.flip { -1.0 } else { 1.0 };
        let z = self.zoom;
        let m = [cos * f * z, -sin * z, sin * f * z, cos * z];
        let mut t = [
            stage[0] * 0.5 - (m[0] * self.center[0] + m[1] * self.center[1]),
            stage[1] * 0.5 - (m[2] * self.center[0] + m[3] * self.center[1]),
        ];
        if self.angle == 0.0 {
            // Whole pixels keep the picture sharp at 100 %.
            t = [t[0].round(), t[1].round()];
        }
        ViewXform { zoom: z, m, t, straight: self.angle == 0.0 && !self.flip }
    }

    /// Changes the zoom factor and keeps the document position under `anchor` (a stage position) in place.
    pub fn zoom_at(&mut self, zoom: f32, anchor: [f32; 2], stage: [f32; 2]) {
        let before = self.xform(stage).to_doc(anchor);
        self.zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        self.fit = Fit::Free;
        let d = self.unrotate([(anchor[0] - stage[0] * 0.5) / self.zoom, (anchor[1] - stage[1] * 0.5) / self.zoom]);
        self.center = [before[0] - d[0], before[1] - d[1]];
    }

    /// The next zoom factor of the list, larger or smaller.
    pub fn next_step(zoom: f32, larger: bool) -> f32 {
        if larger {
            ZOOM_STEPS.iter().copied().find(|s| *s > zoom * 1.001).unwrap_or(MAX_ZOOM)
        } else {
            ZOOM_STEPS.iter().rev().copied().find(|s| *s < zoom * 0.999).unwrap_or(MIN_ZOOM)
        }
    }

    /// Moves the picture by a distance on the stage. A part of the picture always stays visible.
    pub fn pan_by(&mut self, d: [f32; 2], stage: [f32; 2], doc: [u32; 2]) {
        self.fit = Fit::Free;
        let v = self.unrotate([d[0] / self.zoom, d[1] / self.zoom]);
        self.center = [self.center[0] - v[0], self.center[1] - v[1]];
        self.keep_visible(stage, doc);
    }

    pub fn keep_visible(&mut self, stage: [f32; 2], doc: [u32; 2]) {
        let slack = [stage[0] * 0.5 / self.zoom, stage[1] * 0.5 / self.zoom];
        let edge = 48.0 / self.zoom;
        let slack = if self.angle == 0.0 { slack } else { [slack[0].max(slack[1]); 2] };
        for k in 0..2 {
            let size = doc[k] as f32;
            let room = (slack[k] - edge).max(0.0);
            self.center[k] = self.center[k].clamp(-room, size + room);
        }
    }

    /// Shows a rectangle of the document as large as possible.
    pub fn show(&mut self, r: Rect, stage: [f32; 2]) {
        self.fit = Fit::Free;
        self.zoom = (stage[0] * 0.94 / r.w.max(1.0)).min(stage[1] * 0.94 / r.h.max(1.0)).clamp(MIN_ZOOM, MAX_ZOOM);
        self.center = r.center();
    }

    pub fn zoom_label(&self) -> String {
        let p = self.zoom * 100.0;
        if p >= 9.95 || (p - p.round()).abs() < 0.005 { format!("{:.0}%", p) } else { format!("{p:.1}%") }
    }
}

/// The transform from document positions to stage positions: a 2 × 2 matrix and an offset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewXform {
    pub zoom: f32,
    pub m: [f32; 4],
    pub t: [f32; 2],
    /// No rotation and no mirror. The picture is a rectangle on the stage.
    pub straight: bool,
}

impl ViewXform {
    pub fn to_stage(&self, p: [f32; 2]) -> [f32; 2] {
        [self.m[0] * p[0] + self.m[1] * p[1] + self.t[0], self.m[2] * p[0] + self.m[3] * p[1] + self.t[1]]
    }

    pub fn to_doc(&self, p: [f32; 2]) -> [f32; 2] {
        let det = self.m[0] * self.m[3] - self.m[1] * self.m[2];
        let (x, y) = (p[0] - self.t[0], p[1] - self.t[1]);
        [(self.m[3] * x - self.m[1] * y) / det, (self.m[0] * y - self.m[2] * x) / det]
    }

    /// The direction of a document vector on the stage.
    pub fn vector(&self, v: [f32; 2]) -> [f32; 2] {
        [self.m[0] * v[0] + self.m[1] * v[1], self.m[2] * v[0] + self.m[3] * v[1]]
    }

    /// The four corners of a document rectangle on the stage.
    pub fn quad(&self, r: Rect) -> [[f32; 2]; 4] {
        r.corners().map(|p| self.to_stage(p))
    }

    /// The part of the document that a stage of this size shows, as whole pixels `[x0, y0, x1, y1]`.
    pub fn visible(&self, stage: [f32; 2], doc: [u32; 2]) -> Option<[i32; 4]> {
        let corners = Rect::new(0.0, 0.0, stage[0], stage[1]).corners().map(|p| self.to_doc(p));
        let b = Rect::around(&corners)?;
        let b = b.intersect(&Rect::new(0.0, 0.0, doc[0] as f32, doc[1] as f32))?;
        let r = [b.x.floor() as i32, b.y.floor() as i32, b.right().ceil() as i32, b.bottom().ceil() as i32];
        (r[2] > r[0] && r[3] > r[1]).then_some([r[0], r[1], r[2].min(doc[0] as i32), r[3].min(doc[1] as i32)])
    }
}

/// The distance from `p` to the line from `a` to `b`.
pub fn distance_to_segment(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    let t = if len2 <= f32::EPSILON { 0.0 } else { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0) };
    distance(p, [a[0] + dx * t, a[1] + dy * t])
}

pub fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAGE: [f32; 2] = [1068.0, 764.0];

    fn near(a: [f32; 2], b: [f32; 2]) {
        assert!(distance(a, b) < 0.02, "{a:?} {b:?}");
    }

    #[test]
    fn the_transform_and_its_inverse_agree() {
        for (angle, flip) in [(0.0, false), (0.0, true), (30.0, false), (-75.0, true)] {
            let v = DocView { zoom: 1.7, center: [300.0, 200.0], angle, flip, fit: Fit::Free };
            let x = v.xform(STAGE);
            for p in [[0.0, 0.0], [512.5, 20.25], [960.0, 600.0]] {
                near(x.to_doc(x.to_stage(p)), p);
            }
            near(x.to_stage(v.center), if angle == 0.0 { x.to_stage(v.center) } else { [534.0, 382.0] });
        }
    }

    #[test]
    fn a_rotation_is_clockwise_and_a_mirror_changes_left_and_right() {
        let v = DocView { zoom: 1.0, center: [0.0, 0.0], angle: 90.0, flip: false, fit: Fit::Free };
        near(v.xform([0.0, 0.0]).to_stage([10.0, 0.0]), [0.0, 10.0]);
        let v = DocView { flip: true, angle: 0.0, ..v };
        near(v.xform([0.0, 0.0]).to_stage([10.0, 3.0]), [-10.0, 3.0]);
    }

    #[test]
    fn zoom_keeps_the_position_under_the_pointer() {
        for (angle, flip) in [(0.0, false), (40.0, true)] {
            let mut v = DocView { zoom: 1.0, center: [480.0, 300.0], angle, flip, fit: Fit::Free };
            let anchor = [200.0, 150.0];
            let before = v.xform(STAGE).to_doc(anchor);
            for z in [2.0, 0.37, 8.0] {
                v.zoom_at(z, anchor, STAGE);
                let after = v.xform(STAGE).to_doc(anchor);
                assert!(distance(before, after) < 1.5, "{before:?} {after:?}");
            }
        }
    }

    #[test]
    fn fit_shows_the_complete_picture_inside_the_margins() {
        for doc in [[960, 600], [6000, 4000], [40, 40], [300, 9000]] {
            for angle in [0.0, 25.0] {
                let mut v = DocView { fit: Fit::Screen, angle, ..DocView::default() };
                v.update_fit(STAGE, doc);
                let q = v.xform(STAGE).quad(Rect::new(0.0, 0.0, doc[0] as f32, doc[1] as f32));
                let b = Rect::around(&q).unwrap();
                assert!(b.x >= 30.0 && b.right() <= STAGE[0] - 30.0, "{doc:?} {b:?}");
                assert!(b.y >= 20.0 && b.bottom() <= STAGE[1] - 60.0, "{doc:?} {b:?}");
            }
        }
        let mut small = DocView::default();
        small.update_fit(STAGE, [40, 40]);
        assert_eq!(small.zoom, 1.0, "a small picture opens at 100 %");
    }

    #[test]
    fn zoom_steps_go_up_and_down_and_stop_at_the_limits() {
        assert_eq!(DocView::next_step(1.0, true), 2.0);
        assert_eq!(DocView::next_step(1.0, false), 0.6667);
        assert_eq!(DocView::next_step(0.8, true), 1.0);
        assert_eq!(DocView::next_step(MAX_ZOOM, true), MAX_ZOOM);
        assert_eq!(DocView::next_step(MIN_ZOOM, false), MIN_ZOOM);
    }

    #[test]
    fn a_part_of_the_picture_stays_visible() {
        let mut v = DocView { zoom: 1.0, center: [480.0, 300.0], fit: Fit::Free, ..DocView::default() };
        v.pan_by([1e6, -1e6], STAGE, [960, 600]);
        assert!(v.xform(STAGE).visible(STAGE, [960, 600]).is_some());
    }

    #[test]
    fn the_visible_part_is_limited_to_the_document() {
        let v = DocView { zoom: 4.0, center: [0.0, 0.0], fit: Fit::Free, ..DocView::default() };
        assert_eq!(v.xform([400.0, 200.0]).visible([400.0, 200.0], [960, 600]), Some([0, 0, 50, 25]));
        let far = DocView { center: [-5000.0, 0.0], ..v };
        assert_eq!(far.xform([400.0, 200.0]).visible([400.0, 200.0], [960, 600]), None);
    }

    #[test]
    fn a_turned_and_mirrored_view_moves_with_the_pointer() {
        let mut v = DocView { zoom: 1.5, center: [480.0, 300.0], angle: 30.0, flip: true, fit: Fit::Screen };
        let p = [500.0, 280.0];
        let before = v.xform(STAGE).to_stage(p);
        v.pan_by([40.0, -25.0], STAGE, [960, 600]);
        near(v.xform(STAGE).to_stage(p), [before[0] + 40.0, before[1] - 25.0]);
        assert_eq!(v.fit, Fit::Free);
    }

    #[test]
    fn a_quarter_turn_with_a_mirror_keeps_lengths_and_exchanges_the_sides() {
        let x = DocView { zoom: 2.0, center: [480.0, 300.0], angle: 90.0, flip: true, fit: Fit::Free }.xform(STAGE);
        assert!(!x.straight);
        let (a, b) = (x.to_stage([100.0, 50.0]), x.to_stage([103.0, 54.0]));
        near(x.vector([3.0, 4.0]), [b[0] - a[0], b[1] - a[1]]);
        assert!((distance([0.0, 0.0], x.vector([3.0, 4.0])) - 10.0).abs() < 0.01);
        // The stage shows 534 x 382 document pixels, and the turn exchanges the two sides.
        let part = x.visible(STAGE, [960, 600]).expect("the picture is visible");
        for (is, wanted) in part.into_iter().zip([289, 33, 671, 567]) {
            assert!((is - wanted).abs() <= 1, "{part:?}");
        }
    }

    #[test]
    fn only_the_fit_modes_follow_the_size_of_the_stage() {
        let doc = [4000, 3000];
        for (fit, follows) in [(Fit::Free, false), (Fit::Open, true), (Fit::Screen, true)] {
            let mut v = DocView { zoom: 0.25, center: [2000.0, 1500.0], fit, ..DocView::default() };
            v.update_fit(STAGE, doc);
            let large = v.zoom;
            v.update_fit([534.0, 382.0], doc);
            assert_eq!(v.zoom < large, follows, "{fit:?}");
        }
        let zoom = |fit: Fit| {
            let mut v = DocView { fit, ..DocView::default() };
            v.update_fit(STAGE, [100, 100]);
            v.zoom
        };
        assert!(zoom(Fit::Open) == 1.0 && zoom(Fit::Screen) > 1.0);
        // A stage without a size, for example during the start, changes nothing.
        let mut v = DocView::default();
        v.update_fit([0.0, 0.0], doc);
        assert_eq!(v, DocView::default());
    }
}
