//! Paper sizes and length units.

/// Points in 1/100 mm. One point is 1/72 inch.
pub const PT_PER_HMM: f64 = 72.0 / 2540.0;

/// Defines an enum with a stable text key for each variant. The same keys go to the
/// parameter description, to the JSON results and to the project file.
macro_rules! keyed_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $var:ident = $key:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name { $($(#[$vmeta])* $var),+ }

        impl $name {
            pub const KEYS: &'static [&'static str] = &[$($key),+];
            pub const ALL: &'static [$name] = &[$($name::$var),+];

            pub fn key(self) -> &'static str {
                Self::KEYS[self as usize]
            }

            pub fn from_key(key: &str) -> Option<Self> {
                Self::KEYS.iter().position(|k| k.eq_ignore_ascii_case(key)).map(|i| Self::ALL[i])
            }
        }
    };
}
pub(crate) use keyed_enum;

keyed_enum!(
    /// The unit of the lengths in the parameters and the results of a command.
    LengthUnit { In = "in", Mm = "mm", Cm = "cm", Pt = "pt", Pica = "pica" }
);

impl LengthUnit {
    /// The number of points in one unit.
    pub fn points(self) -> f64 {
        match self {
            LengthUnit::In => 72.0,
            LengthUnit::Mm => 72.0 / 25.4,
            LengthUnit::Cm => 72.0 / 2.54,
            LengthUnit::Pt => 1.0,
            LengthUnit::Pica => 12.0,
        }
    }

    pub fn to_pt(self, v: f64) -> f64 {
        v * self.points()
    }

    pub fn from_pt(self, pt: f64) -> f64 {
        pt / self.points()
    }
}

/// One paper size in portrait orientation. The unit is 1/100 mm, the same as in the IPP
/// attribute `media-size`. It holds metric sizes and sizes in inches without rounding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Paper {
    pub key: &'static str,
    /// Group for menus: ISO A, ISO B, SRA, Envelope, JIS, US, Photo.
    pub group: &'static str,
    pub w: i32,
    pub h: i32,
    /// The standard media name for IPP. It is empty when no standard name is known.
    pub media: &'static str,
}

impl Paper {
    pub fn size_pt(&self) -> (f64, f64) {
        (self.w as f64 * PT_PER_HMM, self.h as f64 * PT_PER_HMM)
    }
}

macro_rules! papers {
    ($($group:literal: $($key:literal $w:literal x $h:literal $media:literal),+;)+) => {
        pub const PAPERS: &[Paper] = &[$($(Paper { key: $key, group: $group, w: $w, h: $h, media: $media }),+),+];
        /// The values of the parameter `paper`: all paper sizes, `custom`, and `image` for a
        /// page with the size of the image.
        pub const PAPER_KEYS: &[&str] = &[$($($key),+),+, "custom", "image"];
    };
}

papers! {
    "US":
        "Letter" 21590 x 27940 "na_letter_8.5x11in",
        "Legal" 21590 x 35560 "na_legal_8.5x14in",
        "Tabloid" 27940 x 43180 "na_ledger_11x17in",
        "Executive" 18415 x 26670 "na_executive_7.25x10.5in",
        "HalfLetter" 13970 x 21590 "na_invoice_5.5x8.5in",
        "SuperB" 33020 x 48260 "na_super-b_13x19in",
        "AnsiC" 43180 x 55880 "na_c_17x22in",
        "AnsiD" 55880 x 86360 "na_d_22x34in",
        "AnsiE" 86360 x 111760 "na_e_34x44in",
        "ArchA" 22860 x 30480 "na_arch-a_9x12in",
        "ArchB" 30480 x 45720 "na_arch-b_12x18in",
        "ArchC" 45720 x 60960 "na_arch-c_18x24in",
        "ArchD" 60960 x 91440 "na_arch-d_24x36in",
        "ArchE" 91440 x 121920 "na_arch-e_36x48in";
    "ISO A":
        "A0" 84100 x 118900 "iso_a0_841x1189mm",
        "A1" 59400 x 84100 "iso_a1_594x841mm",
        "A2" 42000 x 59400 "iso_a2_420x594mm",
        "A3" 29700 x 42000 "iso_a3_297x420mm",
        "A3Plus" 32900 x 48300 "",
        "A4" 21000 x 29700 "iso_a4_210x297mm",
        "A5" 14800 x 21000 "iso_a5_148x210mm",
        "A6" 10500 x 14800 "iso_a6_105x148mm",
        "A7" 7400 x 10500 "iso_a7_74x105mm",
        "A8" 5200 x 7400 "iso_a8_52x74mm";
    "ISO B":
        "B0" 100000 x 141400 "iso_b0_1000x1414mm",
        "B1" 70700 x 100000 "iso_b1_707x1000mm",
        "B2" 50000 x 70700 "iso_b2_500x707mm",
        "B3" 35300 x 50000 "iso_b3_353x500mm",
        "B4" 25000 x 35300 "iso_b4_250x353mm",
        "B5" 17600 x 25000 "iso_b5_176x250mm",
        "B6" 12500 x 17600 "iso_b6_125x176mm";
    "SRA":
        "SRA0" 90000 x 128000 "iso_sra0_900x1280mm",
        "SRA1" 64000 x 90000 "iso_sra1_640x900mm",
        "SRA2" 45000 x 64000 "iso_sra2_450x640mm",
        "SRA3" 32000 x 45000 "iso_sra3_320x450mm",
        "SRA4" 22500 x 32000 "iso_sra4_225x320mm";
    "Envelope":
        "C4" 22900 x 32400 "iso_c4_229x324mm",
        "C5" 16200 x 22900 "iso_c5_162x229mm",
        "DL" 11000 x 22000 "iso_dl_110x220mm";
    "JIS":
        "JisB4" 25700 x 36400 "jis_b4_257x364mm",
        "JisB5" 18200 x 25700 "jis_b5_182x257mm";
    "Photo":
        "3.5x5in" 8890 x 12700 "oe_photo-l_3.5x5in",
        "4x6in" 10160 x 15240 "na_index-4x6_4x6in",
        "5x7in" 12700 x 17780 "na_5x7_5x7in",
        "8x10in" 20320 x 25400 "na_govt-letter_8x10in",
        "8x12in" 20320 x 30480 "",
        "11x14in" 27940 x 35560 "na_edp_11x14in",
        "16x20in" 40640 x 50800 "",
        "20x24in" 50800 x 60960 "",
        "20x30in" 50800 x 76200 "",
        "10x15cm" 10000 x 15000 "",
        "13x18cm" 13000 x 18000 "",
        "20x30cm" 20000 x 30000 "",
        "30x40cm" 30000 x 40000 "";
}

/// Finds a paper size by its key. The comparison ignores the letter case.
pub fn find(key: &str) -> Option<&'static Paper> {
    PAPERS.iter().find(|p| p.key.eq_ignore_ascii_case(key))
}

/// Finds the paper with the size `w` x `h` in points, in one of the two orientations.
/// The tolerance is the rounding of a printer driver to whole points.
pub fn find_by_size(w: f64, h: f64) -> Option<&'static Paper> {
    let near = |a: f64, b: f64| (a - b).abs() <= 1.0;
    PAPERS.iter().find(|p| {
        let (pw, ph) = p.size_pt();
        (near(w, pw) && near(h, ph)) || (near(w, ph) && near(h, pw))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_sizes_follow_the_halving_rule() {
        // ISO 216: each size is the half of the size before it, rounded down to whole mm.
        for series in [&["A0", "A1", "A2", "A3", "A4", "A5", "A6", "A7", "A8"][..], &["B0", "B1", "B2", "B3", "B4", "B5", "B6"][..]] {
            for pair in series.windows(2) {
                let (a, b) = (find(pair[0]).unwrap(), find(pair[1]).unwrap());
                assert_eq!(b.h, a.w, "{}", b.key);
                assert_eq!(b.w, a.h / 200 * 100, "{}", b.key);
            }
        }
    }

    #[test]
    fn media_names_contain_the_size_of_the_paper() {
        for p in PAPERS.iter().filter(|p| !p.media.is_empty()) {
            let size = p.media.rsplit('_').next().unwrap();
            let (digits, factor) = match size.strip_suffix("mm") {
                Some(d) => (d, 100.0),
                None => (size.strip_suffix("in").unwrap(), 2540.0),
            };
            let (w, h) = digits.split_once('x').unwrap();
            let hmm = |s: &str| (s.parse::<f64>().unwrap() * factor).round() as i32;
            assert_eq!((hmm(w), hmm(h)), (p.w, p.h), "{}", p.key);
        }
    }

    #[test]
    fn keys_are_unique_and_sizes_are_in_portrait_orientation() {
        let mut seen = std::collections::HashSet::new();
        for p in PAPERS {
            assert!(seen.insert(p.key.to_ascii_lowercase()), "{}", p.key);
            assert!(p.w < p.h, "{}", p.key);
        }
        assert_eq!(PAPER_KEYS.len(), PAPERS.len() + 2);
        assert_eq!(find("letter").unwrap().size_pt(), (612.0, 792.0));
        let (w, h) = find("A4").unwrap().size_pt();
        assert!((w - 595.2756).abs() < 1e-4 && (h - 841.8898).abs() < 1e-4);
        assert_eq!(find_by_size(842.0, 595.0).unwrap().key, "A4");
        assert!(find_by_size(100.0, 100.0).is_none());
    }

    #[test]
    fn units_convert_both_ways() {
        assert_eq!(LengthUnit::Mm.to_pt(25.4), 72.0);
        assert_eq!(LengthUnit::Cm.to_pt(2.54), 72.0);
        assert_eq!(LengthUnit::Pica.to_pt(6.0), LengthUnit::In.to_pt(1.0));
        for u in LengthUnit::ALL {
            assert!((u.from_pt(u.to_pt(3.7)) - 3.7).abs() < 1e-12);
            assert_eq!(LengthUnit::from_key(u.key()), Some(*u));
        }
        assert_eq!(LengthUnit::from_key("MM"), Some(LengthUnit::Mm));
        assert_eq!(LengthUnit::from_key("furlong"), None);
    }
}
