//! The custom shapes of the library. All shapes are drawn by the code in this file.

use std::sync::OnceLock;

use super::boolean::{boolean, combine, unite};
use super::geom::{Matrix, Pt, pt};
use super::path::{Path, PathOp};
use super::shapes::{Shape, rounded_rect};
use super::stroke::{Cap, Join, StrokeStyle, to_path};

/// One shape of the library. All shapes are about 100 units wide.
pub struct Entry {
    pub name: &'static str,
    pub group: &'static str,
    pub path: Path,
}

/// The names of the groups.
pub const GROUPS: [&str; 7] = ["Arrows", "Hearts", "Speech Bubbles", "Badges", "Symbols", "Nature", "Objects"];

pub fn all() -> &'static [Entry] {
    static LIST: OnceLock<Vec<Entry>> = OnceLock::new();
    LIST.get_or_init(build)
}

/// Finds a shape by its name. Upper case and lower case are equal.
pub fn shape(name: &str) -> Option<Path> {
    all().iter().find(|e| e.name.eq_ignore_ascii_case(name)).map(|e| e.path.clone())
}

fn d(text: &str) -> Path {
    Path::from_svg(text).unwrap_or_default()
}

fn circle(x: f64, y: f64, r: f64) -> Path {
    Path::ellipse(pt(x, y), r, r)
}

fn star(n: u32, ratio: f64, corner: f64, smooth: bool) -> Path {
    Shape::Polygon { cx: 50.0, cy: 50.0, radius: 50.0, sides: n, rotation: 0.0, ratio, corner_radius: corner, smooth_indents: smooth }
        .path()
        .unwrap_or_default()
}

fn turn(p: &Path, degrees: f64) -> Path {
    p.transform(Matrix::rotate(degrees).about(pt(50.0, 50.0)))
}

fn line(text: &str, width: f64) -> Path {
    let style = StrokeStyle { width, cap: Cap::Round, join: Join::Round, ..Default::default() };
    to_path(&d(text), &style).unwrap_or_default()
}

fn add(list: &[&Path]) -> Path {
    combine(&list.iter().map(|p| (*p, PathOp::Combine)).collect::<Vec<_>>()).unwrap_or_default()
}

fn minus(a: &Path, b: &Path) -> Path {
    boolean(a, b, PathOp::Subtract).unwrap_or_default()
}

fn both(a: &Path, b: &Path) -> Path {
    boolean(a, b, PathOp::Intersect).unwrap_or_default()
}

/// Copies of a path around the center.
fn around(p: &Path, n: usize) -> Path {
    let copies: Vec<Path> = (0..n).map(|i| turn(p, 360.0 * i as f64 / n as f64)).collect();
    add(&copies.iter().collect::<Vec<_>>())
}

fn build() -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    let mut put = |group: &'static str, name: &'static str, path: Path| {
        out.push(Entry { name, group, path });
    };
    // Arrows
    let g = GROUPS[0];
    let arrow = d("M0 35 H55 V10 L100 50 L55 90 V65 H0 Z");
    put(g, "Arrow Right", arrow.clone());
    put(g, "Arrow Left", turn(&arrow, 180.0));
    put(g, "Arrow Up", turn(&arrow, 270.0));
    put(g, "Arrow Down", turn(&arrow, 90.0));
    put(g, "Arrow Thin", line("M4 50 H96 M66 20 L96 50 L66 80", 8.0));
    put(g, "Arrow Double", d("M0 50 L30 15 V35 H70 V15 L100 50 L70 85 V65 H30 V85 Z"));
    put(g, "Arrow Notched", d("M0 32 H55 V8 L100 50 L55 92 V68 H0 L14 50 Z"));
    put(g, "Chevron", d("M20 0 H50 L85 50 L50 100 H20 L55 50 Z"));
    put(g, "Double Chevron", d("M0 5 H25 L55 50 L25 95 H0 L30 50 Z M45 5 H70 L100 50 L70 95 H45 L75 50 Z"));
    put(g, "Arrow Bent", d("M0 100 V50 C0 25 20 20 35 20 H62 V0 L100 32 L62 64 V44 H40 C30 44 24 48 24 60 V100 Z"));
    put(
        g,
        "Arrow U-Turn",
        d("M0 100 V40 C0 15 18 0 40 0 C62 0 80 15 80 40 V52 H100 L68 88 L36 52 H56 V40 C56 30 50 24 40 24 C30 24 24 30 24 40 V100 Z"),
    );
    put(g, "Arrow Circle", {
        let ring = minus(&circle(50.0, 50.0, 42.0), &circle(50.0, 50.0, 27.0));
        add(&[&minus(&ring, &d("M50 50 L110 50 L110 -10 L50 -10 Z")), &d("M50 -8 L80 15.5 L50 39 Z")])
    });
    put(g, "Arrow Four Ways", around(&d("M50 0 L68 20 H57 V52 H43 V20 H32 Z"), 4));
    put(g, "Cursor", d("M15 0 L85 62 L52 66 L70 100 L54 106 L38 71 L15 92 Z"));
    // Hearts
    let g = GROUPS[1];
    let heart = d("M50 92 C20 66 0 50 0 28 C0 10 14 0 27 0 C38 0 46 6 50 15 C54 6 62 0 73 0 C86 0 100 10 100 28 C100 50 80 66 50 92 Z");
    put(g, "Heart", heart.clone());
    put(g, "Heart Outline", minus(&heart, &heart.transform(Matrix::scale(0.76, 0.76).about(pt(50.0, 41.0)))));
    let crack = d("M50 5 L42 28 L57 42 L44 60 L52 100 L64 100 L56 61 L69 42 L54 28 L60 5 Z").transform(Matrix::scale(0.5, 1.0).about(pt(53.0, 50.0)));
    put(g, "Heart Broken", minus(&heart, &crack));
    // Speech bubbles
    let g = GROUPS[2];
    let tail = d("M22 60 L12 98 L50 70 Z");
    put(g, "Speech Bubble Round", add(&[&Path::ellipse(pt(50.0, 40.0), 50.0, 36.0), &tail]));
    put(g, "Speech Bubble Rectangle", add(&[&Path::rect(0.0, 5.0, 100.0, 65.0), &tail]));
    let soft = rounded_rect(0.0, 5.0, 100.0, 65.0, [16.0; 4]);
    put(g, "Speech Bubble Soft", add(&[&soft, &tail]));
    put(g, "Speech Bubble Text", minus(&add(&[&soft, &tail]), &line("M20 26 H80 M20 48 H62", 7.0)));
    let puffs = [
        circle(28.0, 30.0, 22.0),
        circle(54.0, 24.0, 24.0),
        circle(78.0, 34.0, 20.0),
        circle(68.0, 52.0, 20.0),
        circle(38.0, 52.0, 21.0),
        circle(18.0, 46.0, 16.0),
    ];
    let puff = add(&puffs.iter().collect::<Vec<_>>());
    put(g, "Thought Bubble", add(&[&puff, &circle(22.0, 78.0, 8.0), &circle(8.0, 93.0, 5.0)]));
    put(g, "Speech Bubble Burst", add(&[&star(14, 0.72, 0.0, false).transform(Matrix::scale(1.0, 0.8)), &tail]));
    // Badges
    let g = GROUPS[3];
    put(g, "Star 4 Points", star(4, 0.35, 0.0, false));
    put(g, "Star 5 Points", star(5, 0.382, 0.0, false));
    put(g, "Star 6 Points", star(6, 0.577, 0.0, false));
    put(g, "Star 8 Points", star(8, 0.7, 0.0, false));
    put(g, "Star Soft", star(5, 0.55, 9.0, false));
    put(g, "Sparkle", star(4, 0.28, 0.0, true));
    put(g, "Seal 12", star(12, 0.86, 0.0, false));
    put(g, "Seal 24", star(24, 0.9, 0.0, false));
    put(g, "Seal Soft", star(16, 0.86, 3.5, false));
    put(g, "Seal Scalloped", add(&[&circle(50.0, 50.0, 42.0), &around(&circle(50.0, 9.0, 9.0), 14)]));
    let shield = d("M50 0 C66 11 82 15 96 15 C98 55 88 82 50 100 C12 82 2 55 4 15 C18 15 34 11 50 0 Z");
    put(g, "Shield", shield.clone());
    put(g, "Shield Check", minus(&shield, &line("M28 48 L45 66 L74 32", 11.0)));
    let ribbons = d("M27 60 L14 104 L34 97 L46 112 L54 78 L58 112 L70 97 L88 104 L74 60 Z");
    put(
        g,
        "Award",
        minus(&add(&[&star(16, 0.88, 2.0, false).transform(Matrix::scale(0.8, 0.8).about(pt(50.0, 0.0))), &ribbons]), &circle(50.0, 40.0, 17.0)),
    );
    put(g, "Ribbon", d("M0 34 H22 V20 H78 V34 H100 L89 52 L100 70 H72 V62 H28 V70 H0 L11 52 Z"));
    // Symbols
    let g = GROUPS[4];
    put(g, "Check Mark", line("M8 54 L36 82 L92 20", 15.0));
    put(g, "Cross", line("M14 14 L86 86 M86 14 L14 86", 16.0));
    let plus = d("M36 0 H64 V36 H100 V64 H64 V100 H36 V64 H0 V36 H36 Z");
    put(g, "Plus", plus);
    put(g, "Minus", rounded_rect(0.0, 38.0, 100.0, 24.0, [4.0; 4]));
    let disc = circle(50.0, 50.0, 50.0);
    put(g, "Check Circle", minus(&disc, &line("M27 52 L44 69 L74 34", 10.0)));
    put(g, "Prohibited", {
        let ring = minus(&disc, &circle(50.0, 50.0, 36.0));
        add(&[&ring, &turn(&Path::rect(10.0, 43.0, 80.0, 14.0), 45.0)])
    });
    put(g, "Information", minus(&disc, &add(&[&circle(50.0, 26.0, 7.5), &rounded_rect(43.5, 41.0, 13.0, 38.0, [3.0; 4])])));
    let warning = Shape::Triangle { x: 0.0, y: 4.0, w: 100.0, h: 90.0, radius: 8.0 }.path().unwrap_or_default();
    put(g, "Warning", minus(&warning, &add(&[&circle(50.0, 80.0, 5.5), &d("M43 38 H57 L54 69 H46 Z")])));
    put(
        g,
        "Play",
        Shape::Polygon { cx: 45.0, cy: 50.0, radius: 55.0, sides: 3, rotation: 90.0, ratio: 1.0, corner_radius: 5.0, smooth_indents: false }
            .path()
            .unwrap_or_default(),
    );
    put(g, "Pause", d("M12 5 H40 V95 H12 Z M60 5 H88 V95 H60 Z"));
    put(g, "Fast Forward", d("M0 10 L50 50 V10 L100 50 L50 90 V50 L0 90 Z"));
    put(g, "Menu", line("M9 18 H91 M9 50 H91 M9 82 H91", 14.0));
    put(g, "Search", {
        let ring = minus(&circle(40.0, 40.0, 38.0), &circle(40.0, 40.0, 26.0));
        add(&[&ring, &line("M69 69 L92 92", 14.0)])
    });
    put(g, "Home", minus(&d("M50 4 L100 48 L91 58 L86 54 V96 H14 V54 L9 58 L0 48 Z"), &d("M40 96 V64 H60 V96 Z")));
    let tooth = d("M42 0 H58 L62 22 H38 Z");
    put(g, "Gear", minus(&add(&[&circle(50.0, 50.0, 36.0), &around(&tooth, 8)]), &circle(50.0, 50.0, 15.0)));
    let shackle = minus(&d("M22 48 V30 C22 10 34 0 50 0 C66 0 78 10 78 30 V48 Z"), &d("M34 60 V31 C34 18 41 12 50 12 C59 12 66 18 66 31 V60 Z"));
    put(
        g,
        "Lock",
        minus(
            &add(&[&shackle, &rounded_rect(10.0, 42.0, 80.0, 58.0, [8.0; 4])]),
            &add(&[&circle(50.0, 66.0, 7.0), &Path::rect(46.5, 66.0, 7.0, 18.0)]),
        ),
    );
    put(g, "User", add(&[&circle(50.0, 26.0, 23.0), &d("M6 100 C6 70 24 56 50 56 C76 56 94 70 94 100 Z")]));
    put(g, "Mail", minus(&rounded_rect(0.0, 14.0, 100.0, 72.0, [7.0; 4]), &line("M9 25 L50 56 L91 25", 6.0)));
    put(
        g,
        "Bell",
        add(&[
            &d("M50 4 C30 4 20 19 20 38 C20 60 14 68 6 76 V82 H94 V76 C86 68 80 60 80 38 C80 19 70 4 50 4 Z"),
            &both(&circle(50.0, 86.0, 13.0), &Path::rect(30.0, 87.0, 40.0, 20.0)),
        ]),
    );
    put(g, "Bookmark", d("M18 0 H82 V100 L50 74 L18 100 Z"));
    put(g, "Flag", add(&[&rounded_rect(8.0, 0.0, 9.0, 100.0, [4.0; 4]), &d("M17 8 C38 -4 58 22 92 8 V58 C58 72 38 46 17 58 Z")]));
    put(g, "Map Pin", minus(&d("M50 100 C34 70 14 58 14 36 C14 14 30 0 50 0 C70 0 86 14 86 36 C86 58 66 70 50 100 Z"), &circle(50.0, 36.0, 14.0)));
    put(
        g,
        "Camera",
        minus(
            &add(&[&rounded_rect(0.0, 20.0, 100.0, 66.0, [9.0; 4]), &d("M30 22 L38 8 H62 L70 22 Z")]),
            &minus(&circle(50.0, 53.0, 24.0), &circle(50.0, 53.0, 14.0)),
        ),
    );
    put(g, "Peace", {
        let ring = minus(&disc, &circle(50.0, 50.0, 40.0));
        add(&[&ring, &both(&disc, &line("M50 5 V95 M50 50 L18 82 M50 50 L82 82", 10.0))])
    });
    // Nature
    let g = GROUPS[5];
    put(
        g,
        "Cloud",
        add(&[&circle(28.0, 58.0, 24.0), &circle(52.0, 42.0, 29.0), &circle(78.0, 60.0, 22.0), &rounded_rect(4.0, 56.0, 96.0, 26.0, [13.0; 4])]),
    );
    put(g, "Sun", add(&[&circle(50.0, 50.0, 24.0), &around(&rounded_rect(46.0, 0.0, 8.0, 18.0, [4.0; 4]), 8)]));
    put(g, "Moon", minus(&circle(46.0, 50.0, 46.0), &circle(68.0, 36.0, 40.0)));
    let drop = d("M50 0 C64 26 84 44 84 66 C84 86 69 100 50 100 C31 100 16 86 16 66 C16 44 36 26 50 0 Z");
    put(g, "Drop", drop);
    put(g, "Lightning", d("M58 0 L14 58 H44 L34 100 L86 38 H54 Z"));
    put(g, "Leaf", minus(&d("M8 92 C-6 40 30 4 96 4 C96 66 62 104 18 88 Z"), &line("M4 98 C24 66 44 46 66 32", 4.0)));
    let petal = Path::ellipse(pt(50.0, 22.0), 15.0, 22.0);
    put(g, "Flower", minus(&around(&petal, 6), &circle(50.0, 50.0, 10.0)));
    put(
        g,
        "Clover",
        add(&[
            &around(&heart.transform(Matrix::scale(0.46, 0.5).then(Matrix::translate(27.0, 0.0))).transform(Matrix::rotate(0.0)), 4),
            &line("M50 50 C52 72 58 86 66 98", 5.0),
        ]),
    );
    put(g, "Tree", d("M50 0 L76 32 H64 L86 60 H70 L94 86 H57 V100 H43 V86 H6 L30 60 H14 L36 32 H24 Z"));
    put(g, "Mountain", d("M0 90 L36 22 L54 54 L66 36 L100 90 Z"));
    put(g, "Snowflake", around(&line("M50 50 V4 M50 22 L38 11 M50 22 L62 11 M50 36 L40 27 M50 36 L60 27", 5.0), 6));
    put(g, "Flame", d("M52 0 C58 24 86 38 86 66 C86 88 70 100 50 100 C30 100 14 88 14 66 C14 50 24 42 30 30 C36 36 38 42 39 48 C48 38 54 20 52 0 Z"));
    put(
        g,
        "Paw",
        add(&[
            &Path::ellipse(pt(50.0, 70.0), 25.0, 21.0),
            &Path::ellipse(pt(17.0, 46.0), 10.0, 14.0),
            &Path::ellipse(pt(38.0, 24.0), 11.0, 15.0),
            &Path::ellipse(pt(62.0, 24.0), 11.0, 15.0),
            &Path::ellipse(pt(83.0, 46.0), 10.0, 14.0),
        ]),
    );
    // Objects
    let g = GROUPS[6];
    put(g, "Crown", d("M4 88 L0 26 L26 50 L50 10 L74 50 L100 26 L96 88 Z"));
    put(
        g,
        "Music Note",
        add(&[
            &Path::ellipse(pt(20.0, 84.0), 18.0, 13.0),
            &Path::ellipse(pt(76.0, 74.0), 18.0, 13.0),
            &d("M30 84 V14 L94 0 V74 H84 V26 L38 36 V84 Z"),
        ]),
    );
    put(g, "Puzzle Piece", {
        let base = add(&[
            &Path::rect(0.0, 22.0, 78.0, 78.0),
            &circle(39.0, 14.0, 13.0),
            &circle(88.0, 61.0, 13.0),
            &Path::rect(33.0, 18.0, 12.0, 8.0),
            &Path::rect(74.0, 55.0, 8.0, 12.0),
        ]);
        minus(&base, &add(&[&circle(8.0, 61.0, 12.0), &circle(39.0, 92.0, 12.0)]))
    });
    put(
        g,
        "Light Bulb",
        add(&[
            &d("M50 0 C74 0 88 17 88 38 C88 56 72 62 68 78 H32 C28 62 12 56 12 38 C12 17 26 0 50 0 Z"),
            &rounded_rect(33.0, 82.0, 34.0, 7.0, [3.0; 4]),
            &rounded_rect(38.0, 92.0, 24.0, 7.0, [3.0; 4]),
        ]),
    );
    put(
        g,
        "Cup",
        add(&[
            &d("M8 20 H76 V62 C76 80 66 88 52 88 H32 C18 88 8 80 8 62 Z"),
            &minus(&Path::ellipse(pt(76.0, 44.0), 24.0, 20.0), &Path::ellipse(pt(76.0, 44.0), 13.0, 10.0)),
        ]),
    );
    put(g, "Tag", minus(&d("M0 8 C0 3 3 0 8 0 H46 L100 54 L54 100 L0 46 Z"), &circle(20.0, 20.0, 8.0)));
    put(g, "Ticket", minus(&rounded_rect(0.0, 22.0, 100.0, 56.0, [5.0; 4]), &add(&[&circle(0.0, 50.0, 10.0), &circle(100.0, 50.0, 10.0)])));
    put(g, "Frame", minus(&Path::rect(0.0, 0.0, 100.0, 100.0), &Path::rect(12.0, 12.0, 76.0, 76.0)));
    put(g, "Ring", minus(&disc, &circle(50.0, 50.0, 34.0)));
    put(g, "Half Circle", d("M0 75 A50 50 0 0 1 100 75 Z"));
    put(g, "Quarter Circle", d("M0 100 V0 A100 100 0 0 1 100 100 Z"));
    put(g, "Parallelogram", d("M25 20 H100 L75 80 H0 Z"));
    put(g, "Trapezoid", d("M24 20 H76 L100 80 H0 Z"));
    out.retain_mut(|e| {
        // Overlaps inside one shape must not depend on the fill rule.
        if let Ok(p) = unite(&e.path) {
            e.path = p;
        }
        !e.path.is_empty()
    });
    out
}

/// The point in the center of a shape that has the width and height 100.
pub const CENTER: Pt = pt(50.0, 50.0);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_library_has_at_least_60_valid_shapes() {
        let list = all();
        assert!(list.len() >= 60, "{}", list.len());
        let mut names: Vec<_> = list.iter().map(|e| e.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), list.len(), "two shapes have the same name");
        for e in list {
            assert!(GROUPS.contains(&e.group));
            e.path.check().unwrap();
            let b = e.path.bounds().unwrap();
            assert!(b.w() > 20.0 && b.h() > 20.0 && b.w() < 160.0 && b.h() < 160.0, "{}: {b:?}", e.name);
            assert!(e.path.subpaths.iter().all(|s| s.closed), "{}", e.name);
            let area: f64 = e.path.subpaths.iter().map(super::super::path::Subpath::area).sum();
            assert!(area > 400.0, "{}: area {area}", e.name);
        }
        assert!(shape("heart").is_some() && shape("HEART").is_some() && shape("no such shape").is_none());
    }
}
