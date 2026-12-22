//! Version, licenses and the statement about the proofs.

use rune::{El, col, el, row, text};

use super::path::{FOOT, HEAD, window};
use super::{Dialog, Place};
use crate::app::AppState;
use crate::ui::Ui;
use crate::ui::kit::scroll;
use crate::ui::tokens::*;

/// The libraries of the engine from `rust-engine/Cargo.lock`, with the license from the file of each package.
const LIBRARIES: &[(&str, &str, &str)] = &[
    ("adler2", "2.0.1", "0BSD OR MIT OR Apache-2.0"),
    ("allocator-api2", "0.2.22", "MIT OR Apache-2.0"),
    ("autocfg", "1.5.2", "Apache-2.0 OR MIT"),
    ("bitflags", "2.13.2", "MIT OR Apache-2.0"),
    ("bytemuck", "1.25.2", "Zlib OR Apache-2.0 OR MIT"),
    ("byteorder-lite", "0.1.0", "Unlicense OR MIT"),
    ("cfg-if", "1.0.5", "MIT OR Apache-2.0"),
    ("color_quant", "1.1.0", "MIT"),
    ("core_maths", "0.1.1", "MIT"),
    ("crc32fast", "1.5.6", "MIT OR Apache-2.0"),
    ("crossbeam-deque", "0.8.8", "MIT OR Apache-2.0"),
    ("crossbeam-epoch", "0.9.21", "MIT OR Apache-2.0"),
    ("crossbeam-utils", "0.8.23", "MIT OR Apache-2.0"),
    ("either", "1.19.0", "MIT OR Apache-2.0"),
    ("equivalent", "1.0.3", "Apache-2.0 OR MIT"),
    ("fax", "0.2.7", "MIT"),
    ("fdeflate", "0.3.7", "MIT OR Apache-2.0"),
    ("flate2", "1.1.11", "MIT OR Apache-2.0"),
    ("foldhash", "0.1.5", "Zlib"),
    ("fontdue", "0.9.5", "MIT OR Apache-2.0 OR Zlib"),
    ("gif", "0.14.2", "MIT OR Apache-2.0"),
    ("half", "2.7.1", "MIT OR Apache-2.0"),
    ("hashbrown", "0.15.5", "MIT OR Apache-2.0"),
    ("image", "0.25.10", "MIT OR Apache-2.0"),
    ("image-webp", "0.2.5", "MIT OR Apache-2.0"),
    ("itoa", "1.0.19", "MIT OR Apache-2.0"),
    ("libm", "0.2.16", "MIT"),
    ("memchr", "2.8.4", "Unlicense OR MIT"),
    ("miniz_oxide", "0.8.9", "MIT OR Zlib OR Apache-2.0"),
    ("miniz_oxide", "0.9.1", "MIT OR Zlib OR Apache-2.0"),
    ("moxcms", "0.8.2", "BSD-3-Clause OR Apache-2.0"),
    ("num-traits", "0.2.19", "MIT OR Apache-2.0"),
    ("png", "0.18.1", "MIT OR Apache-2.0"),
    ("proc-macro2", "1.0.107", "MIT OR Apache-2.0"),
    ("pxfm", "0.2.2", "BSD-3-Clause OR Apache-2.0"),
    ("qoi", "0.4.1", "MIT OR Apache-2.0"),
    ("quick-error", "2.0.1", "MIT OR Apache-2.0"),
    ("quote", "1.0.47", "MIT OR Apache-2.0"),
    ("rayon", "1.12.0", "MIT OR Apache-2.0"),
    ("rayon-core", "1.13.0", "MIT OR Apache-2.0"),
    ("serde", "1.0.230", "MIT OR Apache-2.0"),
    ("serde_core", "1.0.230", "MIT OR Apache-2.0"),
    ("serde_derive", "1.0.230", "MIT OR Apache-2.0"),
    ("serde_json", "1.0.157", "MIT OR Apache-2.0"),
    ("simd-adler32", "0.3.10", "MIT"),
    ("syn", "2.0.119", "MIT OR Apache-2.0"),
    ("syn", "3.0.10", "MIT OR Apache-2.0"),
    ("tiff", "0.11.3", "MIT"),
    ("ttf-parser", "0.25.1", "MIT OR Apache-2.0"),
    ("unicode-ident", "1.0.27", "(MIT OR Apache-2.0) AND Unicode-3.0"),
    ("weezl", "0.1.12", "MIT OR Apache-2.0"),
    ("zerocopy", "0.8.66", "BSD-2-Clause OR Apache-2.0 OR MIT"),
    ("zerocopy-derive", "0.8.66", "BSD-2-Clause OR Apache-2.0 OR MIT"),
    ("zlib-rs", "0.6.10", "Zlib"),
    ("zmij", "1.0.23", "MIT"),
    ("zune-core", "0.5.5", "MIT OR Apache-2.0 OR Zlib"),
    ("zune-jpeg", "0.5.17", "MIT OR Apache-2.0 OR Zlib"),
    ("crunchy", "0.2.4", "see the package"),
];
const OTHERS: &[(&str, &str, &str)] = &[
    ("Rune", "framework of the window", "MIT"),
    ("Inter", "font", "SIL OFL 1.1"),
    ("JetBrains Mono", "font", "SIL OFL 1.1"),
    ("Lucide", "reference icons", "ISC and MIT"),
];

const W: f32 = 520.0;
const H: f32 = 440.0;
const INNER: f32 = W - 32.0;

pub struct About;

pub fn open(st: &mut AppState) {
    st.open_dialog(About);
}

impl Dialog for About {
    fn title(&self, _st: &AppState) -> String {
        "About RattleCraft".into()
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Plain { w: W, h: H + HEAD + FOOT }
    }

    fn view(&self, ui: &Ui) -> El {
        let t = ui.t;
        let line = |a: &str, b: &str, c: &str| {
            row()
                .w(INNER - 12.0)
                .h(22.0)
                .items_center()
                .child(row().w(140.0).child(text(a.to_string()).font(TY_SMALL_MED).color(t.text)))
                .child(row().w(150.0).child(text(b.to_string()).font(TY_SMALL).color(t.text3)))
                .child(text(c.to_string()).font(TY_SMALL).color(t.text2))
        };
        let mut list = col().w(INNER - 12.0);
        for (a, b, c) in OTHERS.iter().chain(LIBRARIES) {
            list = list.child(line(a, b, c));
        }
        let proofs = "The folder \u{201c}verification\u{201d} has 244 theorems about the formulas of the engine: geometry, color, layers, history and file \
             formats. The program antt checks them. The theorems are about formulas, and not about the complete program. Tests compare the two.";
        let body = el()
            .size(W, H)
            .child(
                col()
                    .absolute(16.0, 0.0)
                    .w(INNER)
                    .gap(6.0)
                    .child(row().h(24.0).items_center().child(text(format!("Version {}", env!("CARGO_PKG_VERSION"))).font(TY_MED).color(t.text)))
                    .child(ui.paragraph("Photo editor with an engine and a window in Rust. License: Apache-2.0.", INNER))
                    .child(ui.section("Proofs"))
                    .child(ui.paragraph(proofs, INNER))
                    .child(ui.section("Libraries, fonts and icons")),
            )
            .child(col().key("about-libraries").absolute(16.0, H - 274.0).size(INNER, 262.0).scroll(scroll()).child(list));
        window(ui, "About RattleCraft", [W, H], body, ui.hint(format!("{} libraries", LIBRARIES.len())))
    }

    fn confirm(&mut self, _st: &mut AppState) -> bool {
        true
    }
}

pub fn scenes() -> Vec<crate::scenes::Scene> {
    vec![("about", open)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_has_each_library_of_the_engine() {
        let lock = include_str!("../../../rust-engine/Cargo.lock");
        for block in lock.split("[[package]]").filter(|b| b.contains("source = ")) {
            let name = block.lines().find_map(|l| l.strip_prefix("name = ")).unwrap_or("").trim_matches('"');
            assert!(LIBRARIES.iter().any(|(n, _, _)| *n == name), "{name} is not in the list");
        }
    }

    #[test]
    fn done_and_escape_close_the_window() {
        let mut st = AppState::new(true);
        let steps = st.session().past.len();
        open(&mut st);
        st.confirm_dialog();
        assert!(st.dialog.is_none());
        open(&mut st);
        st.cancel_dialog();
        assert!(st.dialog.is_none());
        assert_eq!(st.session().past.len(), steps);
    }
}
