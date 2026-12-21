//! Icons: one family, 24-unit grid, 1.5-unit round strokes. A few icons use a filled part for light and dark.

use rune::Icon;

macro_rules! p {
    ($d:literal) => {
        concat!("<path d=\"", $d, "\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/>")
    };
}
macro_rules! dashed {
    ($d:literal, $a:literal) => {
        concat!("<path d=\"", $d, "\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-dasharray=\"", $a, "\"/>")
    };
}
macro_rules! solid {
    ($d:literal) => {
        concat!("<path d=\"", $d, "\" fill=\"currentColor\"/>")
    };
}
macro_rules! circle {
    ($x:literal, $y:literal, $r:literal) => {
        concat!("<circle cx=\"", $x, "\" cy=\"", $y, "\" r=\"", $r, "\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.5\"/>")
    };
}
macro_rules! dot {
    ($x:literal, $y:literal, $r:literal) => {
        concat!("<circle cx=\"", $x, "\" cy=\"", $y, "\" r=\"", $r, "\" fill=\"currentColor\"/>")
    };
}
macro_rules! rect {
    ($x:literal, $y:literal, $w:literal, $h:literal, $r:literal) => {
        concat!(
            "<rect x=\"", $x, "\" y=\"", $y, "\" width=\"", $w, "\" height=\"", $h, "\" rx=\"", $r,
            "\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.5\"/>"
        )
    };
}
macro_rules! icons {
    ($($id:ident $name:literal [$($body:tt)+])+) => {
        $(pub static $id: Icon = Icon { name: concat!("rattle-", $name), view: 24.0, body: concat!($($body)+) };)+

        #[cfg(test)]
        pub const ALL: &[&Icon] = &[$(&$id),+];
    };
}

icons! {
    // Tools
    MOVE "move" [p!("M12 3v18M3 12h18M9.5 5.5 12 3l2.5 2.5M9.5 18.5 12 21l2.5-2.5M5.5 9.5 3 12l2.5 2.5M18.5 9.5 21 12l-2.5 2.5")]
    MARQUEE "marquee" [dashed!("M5.5 5h13A1.5 1.5 0 0 1 20 6.5v11a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 17.5v-11A1.5 1.5 0 0 1 5.5 5Z", "3 2.7")]
    ELLIPSE_MARQUEE "ellipse-marquee" [dashed!("M12 5c4.7 0 8.5 3.1 8.5 7s-3.8 7-8.5 7-8.5-3.1-8.5-7S7.3 5 12 5Z", "3 2.7")]
    LASSO "lasso" [p!("M7.3 16C4.7 14.8 3 12.6 3 10c0-3.9 4-7 9-7s9 3.1 9 7-4 7-9 7c-.9 0-1.7-.1-2.5-.3"), circle!("7.3", "17.7", "1.9"), p!("M6.8 19.5c-.2.9-.7 1.5-1.6 1.9")]
    POLY_LASSO "poly-lasso" [p!("M5 17 3.5 6.5 13 3.5l7.5 5L18 16l-8 1"), circle!("7.3", "17.7", "1.9"), p!("M6.8 19.5c-.2.9-.7 1.5-1.6 1.9")]
    MAGNETIC_LASSO "magnetic-lasso" [p!("M6 4v7a6 6 0 0 0 12 0V4h-4v7a2 2 0 0 1-4 0V4H6ZM6 7.5h4M14 7.5h4M8 20.5h.01M12 21h.01M16 20.5h.01")]
    WAND "wand" [p!("M4 20 14 10M12.3 8.3l3.4 3.4L14 13.4 10.6 10ZM17.5 3v3M16 4.5h3M20 10v2M19 11h2M9.5 4v2M8.5 5h2")]
    QUICK_SELECT "quick-select" [p!("M12.5 13.5 19 5c.8-1 2.3.4 1.5 1.5l-7.5 7.5M12 13c-1.8-.4-3.2.7-3.3 2.3-.1 1.2-.7 1.8-1.9 2.1 1.3 1.4 5.5 1.2 6.2-1.6.2-.8.1-1.3-.1-1.8"), dashed!("M11 3.7A8.3 8.3 0 0 0 3.8 12a8.3 8.3 0 0 0 1.2 4.3", "2.6 2.6")]
    OBJECT_SELECT "object-select" [p!("M4 8V5.5A1.5 1.5 0 0 1 5.5 4H8M16 4h2.5A1.5 1.5 0 0 1 20 5.5V8M20 16v2.5a1.5 1.5 0 0 1-1.5 1.5H16M8 20H5.5A1.5 1.5 0 0 1 4 18.5V16M8.5 13.5 12 8l3.5 5.5a2 2 0 0 1-1.7 3h-3.6a2 2 0 0 1-1.7-3Z")]
    CROP "crop" [p!("M7 2.5V15a2 2 0 0 0 2 2h12.5M17 21.5V9a2 2 0 0 0-2-2H2.5")]
    SLICE "slice" [p!("M4 6.5A2.5 2.5 0 0 1 6.5 4h11A2.5 2.5 0 0 1 20 6.5v11a2.5 2.5 0 0 1-2.5 2.5h-11A2.5 2.5 0 0 1 4 17.5v-11ZM4 10.5h16M12 10.5V20")]
    FRAME "frame" [p!("M6 3v18M18 3v18M3 6h18M3 18h18")]
    ARTBOARD "artboard" [p!("M7 7h10v10H7V7ZM7 2.5V4M17 2.5V4M7 20v1.5M17 20v1.5M2.5 7H4M2.5 17H4M20 7h1.5M20 17h1.5")]
    EYEDROPPER "eyedropper" [p!("m13 7 4 4M14.8 5.2l.9-.9a2.35 2.35 0 0 1 3.3 0l.7.7a2.35 2.35 0 0 1 0 3.3l-.9.9-4-4ZM13.5 7.5 5 16l-1 4 4-1 8.5-8.5")]
    RULER "ruler" [p!("M15.5 3 21 8.5 8.5 21 3 15.5 15.5 3ZM12.7 5.8l2 2M9.9 8.6l2.7 2.7M7.1 11.4l2 2M4.8 13.7 7 15.9")]
    COUNT "count" [p!("M9 4 7.5 20M16.5 4 15 20M4.5 9h16M3.5 15h16")]
    NOTE "note" [p!("M5.5 4h13A1.5 1.5 0 0 1 20 5.5V14l-6 6H5.5A1.5 1.5 0 0 1 4 18.5v-13A1.5 1.5 0 0 1 5.5 4ZM14 20v-4.5a1.5 1.5 0 0 1 1.5-1.5H20M8 8.5h8M8 12h4")]
    HEAL_SPOT "heal-spot" [p!("m9.2 20.5-5.7-5.7a3.3 3.3 0 0 1 0-4.7l6.6-6.6a3.3 3.3 0 0 1 4.7 0l5.7 5.7a3.3 3.3 0 0 1 0 4.7l-6.6 6.6a3.3 3.3 0 0 1-4.7 0ZM7 7l10 10M10.3 12h.01M12 10.3h.01M13.7 12h.01M12 13.7h.01")]
    HEAL_BRUSH "heal-brush" [p!("M20.5 3.5c-3.6 1.8-7.2 5-9.5 8.2l1.8 1.8c3.2-2.3 6.2-6.3 7.7-10ZM10.5 13c-1.9 0-3.3 1.4-3.3 3.2 0 1.4-.9 1.9-2.2 2 1.3 1.5 3.2 1.9 4.6 1.5 1.9-.6 3-2.3 2.6-4.3M4.5 4v5M2 6.5h5")]
    PATCH "patch" [p!("M6 4h12a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2ZM9 9h6v6H9V9ZM12 4v2M12 18v2M4 12h2M18 12h2")]
    RED_EYE "red-eye" [p!("M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12Z"), circle!("12", "12", "3"), p!("M12 9v6M9 12h6")]
    BRUSH "brush" [p!("M20.5 3.5c-4 2-8 5.5-10.5 9l2 2c3.5-2.5 6.9-7 8.5-11ZM9.5 14C7.5 14 6 15.5 6 17.5c0 1.5-1 2-2.5 2.2C5 21.2 7 21.6 8.5 21.1c2-.6 3.3-2.5 2.8-4.7")]
    PENCIL "pencil" [p!("m4 20 1.2-4.7L16.5 4a2.1 2.1 0 0 1 3 0l.5.5a2.1 2.1 0 0 1 0 3L8.7 18.8 4 20ZM14.5 6l3.5 3.5")]
    MIXER_BRUSH "mixer-brush" [p!("M20.5 3.5c-3.6 1.8-7.2 5-9.5 8.2l1.8 1.8c3.2-2.3 6.2-6.3 7.7-10ZM10.5 13c-1.9 0-3.3 1.4-3.3 3.2 0 1.4-.9 1.9-2.2 2 1.3 1.5 3.2 1.9 4.6 1.5 1.9-.6 3-2.3 2.6-4.3M15 20c1-.8 2-.8 3 0s2 .8 3 0M15 16.5c1-.8 2-.8 3 0s2 .8 3 0")]
    ART_HISTORY "art-history" [p!("M4 12a8 8 0 1 0 2.4-5.7L4 8.7M4 4.2v4.5h4.5M9 15c1.3-2.7 3-4.9 6.3-7-.7 3.7-2.3 6-4.8 7.7L9 15Z")]
    HISTORY_BRUSH "history-brush" [p!("M4 12a8 8 0 1 0 2.4-5.7L4 8.7M4 4.2v4.5h4.5M12 8v4.3l3 1.7")]
    COLOR_REPLACE "color-replace" [p!("M12 3.5s5.5 5.8 5.5 10a5.5 5.5 0 0 1-11 0c0-4.2 5.5-10 5.5-10ZM19 4a6 6 0 0 1 2 4M21 5.2V8h-2.8M9.5 14a2.7 2.7 0 0 0 2.5 2.5")]
    STAMP "stamp" [p!("M5 21h14M6 17.5h12V15a2 2 0 0 0-2-2h-2.3l.8-5a2.5 2.5 0 1 0-5 0l.8 5H8a2 2 0 0 0-2 2v2.5Z")]
    ERASER "eraser" [p!("m8 20-4.3-4.3a2 2 0 0 1 0-2.8l9.2-9.2a2 2 0 0 1 2.8 0l4.6 4.6a2 2 0 0 1 0 2.8L11.5 20H8ZM20.5 20h-9M8.3 8.3l7.4 7.4")]
    MAGIC_ERASER "magic-eraser" [p!("m8 20.5-3.6-3.6a2 2 0 0 1 0-2.8l7.2-7.2a2 2 0 0 1 2.8 0l3.7 3.7a2 2 0 0 1 0 2.8L10.7 20.5H8ZM20 20.5h-9.3M8 10.5l6 6M18.5 2.5v3M17 4h3M7 3v2M6 4h2")]
    BUCKET "bucket" [p!("m10.5 3.5 8 8-6.8 6.8a2 2 0 0 1-2.8 0l-5.2-5.2a2 2 0 0 1 0-2.8l6.8-6.8ZM3.2 12h14.6M20 15.5s1.7 2 1.7 3.2a1.7 1.7 0 0 1-3.4 0c0-1.2 1.7-3.2 1.7-3.2Z")]
    GRADIENT "gradient" [p!("M5.5 5h13A1.5 1.5 0 0 1 20 6.5v11a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 17.5v-11A1.5 1.5 0 0 1 5.5 5ZM8 5v14M11.5 5v14"), dot!("15", "8.2", ".9"), dot!("15", "12", ".9"), dot!("15", "15.8", ".9"), dot!("17.8", "10.1", ".9"), dot!("17.8", "13.9", ".9")]
    BLUR "blur" [p!("M12 3.5s6 6.2 6 10.7a6 6 0 0 1-12 0C6 9.7 12 3.5 12 3.5Z")]
    SHARPEN "sharpen" [p!("M12 4 20 19H4L12 4ZM12 10.5 9.5 15.5h5L12 10.5Z")]
    SMUDGE "smudge" [p!("M9 14V5.2a1.6 1.6 0 0 1 3.2 0V11l4.6 1a2.5 2.5 0 0 1 2 2.9l-.5 2.8a3.5 3.5 0 0 1-3.4 2.8h-3.7a4 4 0 0 1-3.2-1.6L5 15.1a1.5 1.5 0 0 1 2.3-1.9L9 14.8")]
    DODGE "dodge" [circle!("10", "9", "5.5"), p!("m14 13.2 6 7.3")]
    BURN "burn" [p!("M12.5 3c.5 3-3.5 4.8-3.5 8.2 0 .9.3 1.6.8 2.2-1.3-.2-2.2-1.1-2.5-2.4C6 12.3 5.5 13.7 5.5 15a6.5 6.5 0 0 0 13 0c0-4.5-3.5-7-6-12Z")]
    SPONGE "sponge" [p!("M7.5 6h9A3.5 3.5 0 0 1 20 9.5v5a3.5 3.5 0 0 1-3.5 3.5h-9A3.5 3.5 0 0 1 4 14.5v-5A3.5 3.5 0 0 1 7.5 6Z"), dot!("8.5", "10", "1.1"), dot!("12.5", "9.3", ".8"), dot!("15.5", "11.5", "1.1"), dot!("11", "13.5", ".9"), dot!("14.5", "15", ".8"), dot!("7.8", "14.3", ".8")]
    PEN "pen" [p!("m4 20 1.6-7.2L13 5.5l5.5 5.5-7.3 7.4L4 20ZM4 20l5.8-5.8M13 5.5l1.7-1.7a1.5 1.5 0 0 1 2.1 0l3.4 3.4a1.5 1.5 0 0 1 0 2.1L18.5 11"), circle!("11", "13", "1.3")]
    PATH_SELECT "path-select" [p!("M7 3.5v14.3l3.7-3.5 2.4 5.7 2.5-1-2.4-5.7h5L7 3.5Z")]
    DIRECT_SELECT "direct-select" [p!("M6 3v12.3l3.2-3 2 4.9 2.2-.9-2-4.9h4.3L6 3Z"), rect!("16", "16", "5", "5", "1")]
    ANCHOR_ADD "anchor-add" [p!("m4 20 1.6-7.2L13 5.5l5.5 5.5-7.3 7.4L4 20ZM4 20l5.8-5.8M19 15.5v5M16.5 18h5"), circle!("11", "13", "1.3")]
    AREA_NEW "area-new" [rect!("5", "5", "14", "14", "1.5")]
    AREA_ADD "area-add" [p!("M5.5 4H14a1.5 1.5 0 0 1 1.5 1.5v3h3A1.5 1.5 0 0 1 20 10v8.5a1.5 1.5 0 0 1-1.5 1.5H10a1.5 1.5 0 0 1-1.5-1.5v-3h-3A1.5 1.5 0 0 1 4 14V5.5A1.5 1.5 0 0 1 5.5 4Z")]
    AREA_SUBTRACT "area-subtract" [p!("M15.5 8.5v-3A1.5 1.5 0 0 0 14 4H5.5A1.5 1.5 0 0 0 4 5.5V14a1.5 1.5 0 0 0 1.5 1.5h3V10A1.5 1.5 0 0 1 10 8.5h5.5Z"), dashed!("M18.5 8.5A1.5 1.5 0 0 1 20 10v8.5a1.5 1.5 0 0 1-1.5 1.5H10a1.5 1.5 0 0 1-1.5-1.5", "2 2.6")]
    AREA_INTERSECT "area-intersect" [solid!("M8.5 8.5h7v7h-7Z"), dashed!("M15.5 5.5A1.5 1.5 0 0 0 14 4H5.5A1.5 1.5 0 0 0 4 5.5V14a1.5 1.5 0 0 0 1.5 1.5", "2 2.6"), dashed!("M18.5 8.5A1.5 1.5 0 0 1 20 10v8.5a1.5 1.5 0 0 1-1.5 1.5H10a1.5 1.5 0 0 1-1.5-1.5", "2 2.6")]
    AREA_EXCLUDE "area-exclude" [rect!("4", "4", "11.5", "11.5", "1.5"), rect!("8.5", "8.5", "11.5", "11.5", "1.5")]
    SHAPE "shape" [rect!("3.5", "3.5", "11", "11", "1.5"), circle!("15", "15", "5.5")]
    RECT "rect" [rect!("4", "5.5", "16", "13", "1.5")]
    ROUND_RECT "round-rect" [rect!("4", "5.5", "16", "13", "4.5")]
    ELLIPSE "ellipse" [circle!("12", "12", "8")]
    TRIANGLE "triangle" [p!("M12 4.5 20.5 19h-17L12 4.5Z")]
    POLYGON "polygon" [p!("M12 3.5 20.5 9.8l-3.2 10H6.7l-3.2-10L12 3.5Z")]
    STAR "star" [p!("m12 3.5 2.6 5.4 5.9.8-4.3 4.1 1 5.9L12 16.9l-5.2 2.8 1-5.9-4.3-4.1 5.9-.8L12 3.5Z")]
    LINE "line" [p!("M5 19 19 5")]
    TYPE "type" [p!("M5 7V4.5h14V7M12 4.5v15M9 19.5h6")]
    TYPE_VERTICAL "type-vertical" [p!("M4 6V4h9v2M8.5 4v16M6.5 20h4M18 4v15M15.5 16.5 18 19l2.5-2.5")]
    TRANSFORM "transform" [p!("M6.5 6.5h11v11h-11v-11Z"), rect!("3.5", "3.5", "3", "3", ".6"), rect!("17.5", "3.5", "3", "3", ".6"), rect!("3.5", "17.5", "3", "3", ".6"), rect!("17.5", "17.5", "3", "3", ".6")]
    WARP "warp" [p!("M4 5c4 1.5 4-1.5 8 0s4 1.5 8 0v14c-4 1.5-4-1.5-8 0s-4 1.5-8 0V5ZM4 12c4 1.5 4-1.5 8 0s4 1.5 8 0M12 5v14")]
    LIQUIFY "liquify" [p!("M3.5 7c3 0 3 3 6 3s3-3 6-3 2.5 1.5 5 1.5M3.5 12c3 0 4 4 8 4 3 0 4-2.5 5-4s2.5-1 4 0M3.5 17c3 0 4 3 7 3")]
    PUPPET "puppet" [circle!("12", "5.5", "2.5"), p!("M12 8v6.5M5 11l7-1.5 7 1.5M12 14.5 8 21M12 14.5 16 21")]
    PERSPECTIVE "perspective" [p!("M8 5h8l5 14H3L8 5ZM12 5v14M5.5 12h13")]
    CUBE "cube" [p!("M12 2.8 20 7.2v9.6l-8 4.4-8-4.4V7.2l8-4.4ZM4 7.2l8 4.4 8-4.4M12 11.6v9.6")]
    HAND "hand" [p!("M8 12.5V5.8a1.5 1.5 0 0 1 3 0V11M11 11V4.3a1.5 1.5 0 0 1 3 0V11M14 11V5.8a1.5 1.5 0 0 1 3 0V13M17 9.3a1.5 1.5 0 0 1 3 0v5.2a7 7 0 0 1-7 7h-1.3c-2 0-3.7-.8-4.9-2.4L3.6 15a1.5 1.5 0 0 1 2.3-1.9L8 15.2")]
    ROTATE_VIEW "rotate-view" [p!("M4.5 12a7.5 7.5 0 0 1 13-5.1L20 9.5M20 5v4.5h-4.5M12 8.5l3.5 3.5-3.5 3.5L8.5 12 12 8.5ZM19.5 12.5a7.5 7.5 0 0 1-13 4.6")]
    ZOOM "zoom" [circle!("10.5", "10.5", "6.5"), p!("m20.5 20.5-5.3-5.3M10.5 8v5M8 10.5h5")]

    // Interface
    SEARCH "search" [circle!("10.5", "10.5", "6.5"), p!("m20.5 20.5-5.3-5.3")]
    UNDO "undo" [p!("M8 4 3.5 8.5 8 13M3.5 8.5H14a6 6 0 0 1 0 12h-4")]
    REDO "redo" [p!("m16 4 4.5 4.5L16 13M20.5 8.5H10a6 6 0 0 0 0 12h4")]
    PLUS "plus" [p!("M12 5v14M5 12h14")]
    MINUS "minus" [p!("M5 12h14")]
    CLOSE "close" [p!("m6 6 12 12M18 6 6 18")]
    CHECK "check" [p!("m5 12.5 4.5 4.5L19 7.5")]
    CHEVRON_DOWN "chevron-down" [p!("m7 10 5 5 5-5")]
    CHEVRON_UP "chevron-up" [p!("m7 14 5-5 5 5")]
    CHEVRON_RIGHT "chevron-right" [p!("m10 7 5 5-5 5")]
    CHEVRON_LEFT "chevron-left" [p!("m14 7-5 5 5 5")]
    ARROW_LEFT "arrow-left" [p!("M20 12H4M10 6l-6 6 6 6")]
    ARROW_UP "arrow-up" [p!("M12 20V4M6 10l6-6 6 6")]
    ARROW_DOWN "arrow-down" [p!("M12 4v16M6 14l6 6 6-6")]
    MORE "more" [dot!("5.5", "12", "1.5"), dot!("12", "12", "1.5"), dot!("18.5", "12", "1.5")]
    SLIDERS "sliders" [p!("M4 7h8.5M17.5 7H20M4 17h2.5M11.5 17H20"), circle!("15", "7", "2.3"), circle!("9", "17", "2.3")]
    SETTINGS "settings" [circle!("12", "12", "3"), p!("m10.2 3.5-.5 2.4-1.7 1-2.3-.8L3.9 9.2l1.8 1.7v2.2l-1.8 1.7 1.8 3.1 2.3-.8 1.7 1 .5 2.4h3.6l.5-2.4 1.7-1 2.3.8 1.8-3.1-1.8-1.7v-2.2l1.8-1.7-1.8-3.1-2.3.8-1.7-1-.5-2.4h-3.6Z")]
    INFO "info" [circle!("12", "12", "8.5"), p!("M12 11v5M12 8h.01")]
    WARNING "warning" [p!("M12 4 21 19.5H3L12 4ZM12 10v4.5M12 17h.01")]
    EXPORT "export" [p!("M12 15V3.8M7.5 8 12 3.5 16.5 8M4.5 14v4.5a2 2 0 0 0 2 2h11a2 2 0 0 0 2-2V14")]
    IMPORT "import" [p!("M12 3.5v11.2M7.5 10.5 12 15l4.5-4.5M4.5 14v4.5a2 2 0 0 0 2 2h11a2 2 0 0 0 2-2V14")]
    SAVE "save" [p!("M5.5 4H16l4 4v10.5a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 18.5v-13A1.5 1.5 0 0 1 5.5 4ZM8 4v4.5h7V4M7.5 20v-6h9v6")]
    PRINT "print" [p!("M7 8.5V3.5h10v5M7 17H5a1.5 1.5 0 0 1-1.5-1.5V10A1.5 1.5 0 0 1 5 8.5h14a1.5 1.5 0 0 1 1.5 1.5v5.5A1.5 1.5 0 0 1 19 17h-2M7 14h10v6.5H7V14Z")]
    COPY "copy" [rect!("8.5", "8.5", "11.5", "11.5", "2"), p!("M15.5 5.5V6M5.5 15.5H5A1.5 1.5 0 0 1 3.5 14V5A1.5 1.5 0 0 1 5 3.5h9A1.5 1.5 0 0 1 15.5 5v.5")]
    SWAP "swap" [p!("M4 8.5h14M14.5 5 18 8.5 14.5 12M20 15.5H6M9.5 12 6 15.5 9.5 19")]
    RESET "reset" [p!("M4 12a8 8 0 1 0 2.4-5.7L4 8.7M4 4.2v4.5h4.5")]
    FULLSCREEN "fullscreen" [p!("M4 9V5.5A1.5 1.5 0 0 1 5.5 4H9M15 4h3.5A1.5 1.5 0 0 1 20 5.5V9M20 15v3.5a1.5 1.5 0 0 1-1.5 1.5H15M9 20H5.5A1.5 1.5 0 0 1 4 18.5V15")]
    GRID "grid" [rect!("4", "4", "6.5", "6.5", "1.2"), rect!("13.5", "4", "6.5", "6.5", "1.2"), rect!("4", "13.5", "6.5", "6.5", "1.2"), rect!("13.5", "13.5", "6.5", "6.5", "1.2")]
    LIST "list" [p!("M8.5 6.5H20M8.5 12H20M8.5 17.5H20M4.5 6.5h.01M4.5 12h.01M4.5 17.5h.01")]
    KEYBOARD "keyboard" [rect!("3", "6", "18", "12", "2"), p!("M7 10h.01M10.3 10h.01M13.7 10h.01M17 10h.01M8.5 14.3h7")]
    COMPARE "compare" [p!("M12 3v18M9 6H5.5A1.5 1.5 0 0 0 4 7.5v9A1.5 1.5 0 0 0 5.5 18H9M15 6h3.5A1.5 1.5 0 0 1 20 7.5v9a1.5 1.5 0 0 1-1.5 1.5H15")]
    NAVIGATOR "navigator" [p!("M4 5.5 9.3 4l5.4 2L20 4.5v14L14.7 20l-5.4-2L4 19.5v-14ZM9.3 4v14M14.7 6v14")]
    PIN "pin" [p!("M9 3.5h6l-.8 6 3.3 3.5h-11l3.3-3.5-.8-6ZM12 13v7.5")]

    // Panels
    PROPERTIES "properties" [p!("M4 7h8.5M17.5 7H20M4 17h2.5M11.5 17H20"), circle!("15", "7", "2.3"), circle!("9", "17", "2.3")]
    ADJUSTMENTS "adjustments" [circle!("12", "12", "8.5"), p!("M12 3.5v17M12 7.3h7M12 11h8.4M12 14.7h8M12 18.3h5.5")]
    COLOR "color" [p!("M12 3.5a8.5 8.5 0 0 0 0 17c1.2 0 1.9-.8 1.9-1.8 0-1.4-1.2-1.7-1.2-3 0-1 .8-1.7 1.9-1.7h2.2a3.7 3.7 0 0 0 3.7-3.7c0-3.8-3.8-6.8-8.5-6.8Z"), dot!("7.7", "12.3", "1.1"), dot!("9.5", "8.2", "1.1"), dot!("14.3", "7.7", "1.1")]
    SWATCHES "swatches" [rect!("4", "4", "4.7", "4.7", "1"), rect!("10", "4", "4.7", "4.7", "1"), rect!("16", "4", "4", "4.7", "1"), rect!("4", "10", "4.7", "4.7", "1"), rect!("10", "10", "4.7", "4.7", "1"), rect!("4", "16", "4.7", "4", "1")]
    BRUSHES "brushes" [p!("M8 3.5v6.2c0 1-.5 1.6-1 2.3-.7.9-1 1.8-1 3 0 2.5 1.3 5.5 3 5.5s3-3 3-5.5c0-1.2-.3-2.1-1-3-.5-.7-1-1.3-1-2.3V3.5M8 9.5h2M17 3.5v9M15.5 12.5h3l.5 2.5c0 2-1 5.5-2 5.5s-2-3.5-2-5.5l.5-2.5Z")]
    CHARACTER "character" [p!("m3.5 18 5-12.5L13.5 18M5.3 13.8h6.4"), circle!("17.3", "14.7", "3.2"), p!("M20.5 11.5V18")]
    PARAGRAPH "paragraph" [p!("M18 4.5H9.5a4 4 0 0 0 0 8H12M12 4.5V20M16 4.5V20")]
    HISTORY "history" [p!("M4 12a8 8 0 1 0 2.4-5.7L4 8.7M4 4.2v4.5h4.5M12 8v4.3l3 1.7")]
    ACTIONS "actions" [p!("M8 5.5v13l10.5-6.5L8 5.5Z")]
    HISTOGRAM "histogram" [p!("M4 20V9.5M7.2 20v-7M10.4 20V6M13.6 20V4M16.8 20v-9M20 20v-5")]
    CHANNELS "channels" [circle!("12", "9", "5"), circle!("8.8", "14.7", "5"), circle!("15.2", "14.7", "5")]
    PATHS "paths" [p!("M6.5 17C6.5 10.5 10.5 6.5 17 6.5"), rect!("4.5", "17", "4", "4", ".8"), rect!("17", "4.5", "4", "4", ".8"), p!("M6.5 13V6M6.5 6h5")]
    LAYERS "layers" [p!("m12 3.5 9 4.7-9 4.7-9-4.7 9-4.7ZM3 12.3 12 17l9-4.7M3 16.3 12 21l9-4.7")]
    TIMELINE "timeline" [rect!("3.5", "5", "17", "14", "2"), p!("M8 5v14M16 5v14M3.5 9.7H8M3.5 14.3H8M16 9.7h4.5M16 14.3h4.5")]
    AI "ai" [p!("M10.5 4.5 12.2 9a2 2 0 0 0 1.2 1.2l4.6 1.8-4.6 1.8a2 2 0 0 0-1.2 1.2l-1.7 4.5L8.8 15a2 2 0 0 0-1.2-1.2L3 12l4.6-1.8A2 2 0 0 0 8.8 9l1.7-4.5ZM18.5 3v4M16.5 5h4M19 17v3M17.5 18.5h3")]
    PLUGIN "plugin" [p!("M9 3v5M15 3v5M6 8h12v3a6 6 0 0 1-12 0V8ZM12 17v4")]
    CODE "code" [p!("m8 7-5 5 5 5M16 7l5 5-5 5M13.5 5l-3 14")]
    STYLES "styles" [p!("M13 5.3c-2.6-.8-3.7.5-4.1 2.7L7 18.3c-.3 1.6-1.2 2.2-2.6 1.9M5.5 10.3h6M13.5 12.3l5.2 6.2M18.7 12.3l-5.2 6.2")]
    PATTERN "pattern" [rect!("4", "4", "16", "16", "2"), p!("M4 12h16M12 4v16"), dot!("8", "8", "1.3"), dot!("16", "16", "1.3")]
    LIBRARY "library" [p!("M5 4h3.5v16H5V4ZM8.5 4H12v16H8.5V4ZM13 5l3.3-.9L20 19l-3.3.9L13 5ZM5 8h3.5M8.5 16H12")]
    DATA "data" [p!("M4 6.5C4 5.1 7.6 4 12 4s8 1.1 8 2.5S16.4 9 12 9 4 7.9 4 6.5ZM4 6.5v11C4 18.9 7.6 20 12 20s8-1.1 8-2.5v-11M4 12c0 1.4 3.6 2.5 8 2.5s8-1.1 8-2.5")]

    // Layers
    EYE "eye" [p!("M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12Z"), circle!("12", "12", "2.8")]
    EYE_OFF "eye-off" [p!("M10 5.7c.6-.1 1.3-.2 2-.2 6 0 9.5 6.5 9.5 6.5s-.9 1.7-2.6 3.4M6.3 7.2C3.8 9 2.5 12 2.5 12s3.5 6.5 9.5 6.5c1.8 0 3.4-.6 4.7-1.4M3.5 3.5l17 17")]
    LOCK "lock" [rect!("5", "10.5", "14", "10", "2"), p!("M8 10.5V7.5a4 4 0 0 1 8 0v3")]
    UNLOCK "unlock" [rect!("5", "10.5", "14", "10", "2"), p!("M8 10.5V7.5a4 4 0 0 1 7.7-1.5")]
    ALPHA_LOCK "alpha-lock" [rect!("4", "4", "16", "16", "2"), solid!("M4 6a2 2 0 0 1 2-2h6v8H4V6ZM12 12h8v6a2 2 0 0 1-2 2h-6v-8Z")]
    FOLDER "folder" [p!("M3.5 18V6A1.5 1.5 0 0 1 5 4.5h4L11 7h8a1.5 1.5 0 0 1 1.5 1.5V18a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 18Z")]
    MASK "mask" [rect!("3.5", "5", "17", "14", "2"), circle!("12", "12", "3.7")]
    TRASH "trash" [p!("M4.5 6.5h15M9 6.5V4.8c0-.7.5-1.3 1.3-1.3h3.4c.8 0 1.3.6 1.3 1.3v1.7M6.5 6.5l.8 12.3c0 1 .8 1.7 1.7 1.7h6c.9 0 1.7-.7 1.7-1.7l.8-12.3M10 10.5v6M14 10.5v6")]
    LINK "link" [p!("M10 14a4 4 0 0 0 5.7 0l3-3A4 4 0 0 0 13 5.3l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3A4 4 0 0 0 11 18.7l1-1")]
    CLIP "clip" [p!("M7 5v7a3 3 0 0 0 3 3h7M13.5 11.5 17 15l-3.5 3.5")]
    SMART_OBJECT "smart-object" [p!("M13 20H6.5A1.5 1.5 0 0 1 5 18.5v-13A1.5 1.5 0 0 1 6.5 4H14l5 5v4M14 4v5h5"), rect!("15", "15", "6", "6", "1")]
    IMAGE "image" [rect!("3.5", "5", "17", "14", "2"), circle!("8.5", "9.7", "1.5"), p!("m3.5 16 5-4.5 4 3.7 3-2.7 5 4.5")]
    ADD_ADJUSTMENT "add-adjustment" [circle!("12", "12", "8.5"), solid!("M12 3.5a8.5 8.5 0 0 1 0 17v-17Z")]
    MERGE "merge" [p!("M6 4v3.5a4.5 4.5 0 0 0 4.5 4.5h3A4.5 4.5 0 0 0 18 7.5V4M12 12v8.5M8.5 17l3.5 3.5 3.5-3.5")]
    SUBJECT "subject" [circle!("12", "9.5", "3.3"), p!("M5.7 20c.6-3.3 3.1-5.2 6.3-5.2s5.7 1.9 6.3 5.2M3 7V4.5A1.5 1.5 0 0 1 4.5 3H7M17 3h2.5A1.5 1.5 0 0 1 21 4.5V7")]
    CUTOUT "cutout" [circle!("12", "9.5", "3.3"), p!("M5.7 20c.6-3.3 3.1-5.2 6.3-5.2s5.7 1.9 6.3 5.2"), dashed!("M3.5 9V5.5a2 2 0 0 1 2-2H9M15 3.5h3.5a2 2 0 0 1 2 2V9", "2.3 2.3")]

    // Align and type
    ALIGN_LEFT "align-left" [p!("M4 3.5v17"), rect!("7", "6", "13", "4.5", "1"), rect!("7", "13.5", "8", "4.5", "1")]
    ALIGN_CENTER_H "align-center-h" [p!("M12 3.5V6M12 10.5v3M12 18v2.5"), rect!("5", "6", "14", "4.5", "1"), rect!("8", "13.5", "8", "4.5", "1")]
    ALIGN_RIGHT "align-right" [p!("M20 3.5v17"), rect!("4", "6", "13", "4.5", "1"), rect!("9", "13.5", "8", "4.5", "1")]
    ALIGN_TOP "align-top" [p!("M3.5 4h17"), rect!("6", "7", "4.5", "13", "1"), rect!("13.5", "7", "4.5", "8", "1")]
    ALIGN_MIDDLE_V "align-middle-v" [p!("M3.5 12H6M10.5 12h3M18 12h2.5"), rect!("6", "5", "4.5", "14", "1"), rect!("13.5", "8", "4.5", "8", "1")]
    ALIGN_BOTTOM "align-bottom" [p!("M3.5 20h17"), rect!("6", "4", "4.5", "13", "1"), rect!("13.5", "9", "4.5", "8", "1")]
    DISTRIBUTE_H "distribute-h" [p!("M4 4v16M20 4v16"), rect!("9.5", "6.5", "5", "11", "1")]
    DISTRIBUTE_V "distribute-v" [p!("M4 4h16M4 20h16"), rect!("6.5", "9.5", "11", "5", "1")]
    TEXT_LEFT "text-left" [p!("M4 6h16M4 10h10M4 14h16M4 18h10")]
    TEXT_CENTER "text-center" [p!("M4 6h16M7 10h10M4 14h16M7 18h10")]
    TEXT_RIGHT "text-right" [p!("M4 6h16M10 10h10M4 14h16M10 18h10")]
    TEXT_JUSTIFY "text-justify" [p!("M4 6h16M4 10h16M4 14h16M4 18h10")]
    BOLD "bold" [p!("M7.5 5H13a3.3 3.3 0 0 1 0 6.7H7.5V5ZM7.5 11.7h6.3a3.6 3.6 0 0 1 0 7.3H7.5v-7.3Z")]
    ITALIC "italic" [p!("M10.5 5H17M7 19h6.5M14 5l-4 14")]
    UNDERLINE "underline" [p!("M7 4.5V11a5 5 0 0 0 10 0V4.5M5.5 20h13")]
    STRIKETHROUGH "strikethrough" [p!("M16.5 7.5C16 5.7 14.3 4.5 12 4.5c-2.6 0-4.4 1.4-4.4 3.4 0 1.7 1.2 2.6 3 3.1M4 12h16M7.3 16c.4 2.1 2.3 3.5 4.9 3.5 2.7 0 4.5-1.4 4.5-3.6 0-.6-.1-1.1-.4-1.6")]
    SUPERSCRIPT "superscript" [p!("m4 7 8 11M12 7 4 18M16 8.5c0-1.4 1-2.3 2.3-2.3s2.2.8 2.2 1.9c0 1.6-1.5 2.1-4.5 4.4h4.6")]
    SUBSCRIPT "subscript" [p!("m4 5 8 11M12 5 4 16M16 16.5c0-1.4 1-2.3 2.3-2.3s2.2.8 2.2 1.9c0 1.6-1.5 2.1-4.5 4.4h4.6")]

    // Adjustments
    BRIGHTNESS "brightness" [circle!("12", "12", "4"), p!("M12 3v2M12 19v2M5.6 5.6 7 7M17 17l1.4 1.4M3 12h2M19 12h2M5.6 18.4 7 17M17 7l1.4-1.4")]
    CONTRAST "contrast" [circle!("12", "12", "8.5"), solid!("M12 3.5a8.5 8.5 0 0 1 0 17v-17Z")]
    LEVELS "levels" [p!("M4 17c2 0 2.5-9 5-9s2 5 4 5 2-4 3.5-4S18.5 17 20 17H4ZM6 20.5h.01M12 20.5h.01M18 20.5h.01")]
    CURVES "curves" [rect!("4", "4", "16", "16", "2"), p!("M4.5 19.5C10 19 9 5 19.5 4.5")]
    EXPOSURE "exposure" [rect!("4", "4", "16", "16", "2"), p!("M19.3 4.7 4.7 19.3M7.5 9h4M9.5 7v4M13 16h4")]
    VIBRANCE "vibrance" [p!("M12 20 3.8 5.5h16.4L12 20Z"), solid!("M7.8 12.5h8.4L12 20l-4.2-7.5Z")]
    HUE "hue" [circle!("12", "12", "8.5"), circle!("12", "12", "3.5"), p!("M12 3.5v5M19.4 16.3 15 13.8M4.6 16.3 9 13.8")]
    BALANCE "balance" [p!("M12 4v16M8 20h8M5 7l7-1.5L19 7M5 7l-2.5 6.5a2.8 2.8 0 0 0 5 0L5 7ZM19 7l-2.5 6.5a2.8 2.8 0 0 0 5 0L19 7Z")]
    BLACK_WHITE "black-white" [rect!("4", "4", "16", "16", "2"), solid!("M4 6a2 2 0 0 1 2-2h12L4 18V6Z")]
    PHOTO_FILTER "photo-filter" [circle!("13", "11", "7"), p!("M8 16 3.5 20.5M10 11a3 3 0 0 1 3-3")]
    MIXER "mixer" [p!("M6 4v7M6 15v5M12 4v2.5M12 10.5V20M18 4v9M18 17v3"), circle!("6", "13", "2"), circle!("12", "8.5", "2"), circle!("18", "15", "2")]
    LUT "lut" [p!("M12 3 20 7.5v9L12 21l-8-4.5v-9L12 3ZM4 7.5 12 12l8-4.5M12 12v9M8 5.2l8 4.6M16 5.2 8 9.8")]
    INVERT "invert" [rect!("4", "4", "16", "16", "2"), solid!("M12 4h6a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2h-6V4Z")]
    POSTERIZE "posterize" [p!("M4 20v-4h4v-4h4V8h4V4h4")]
    THRESHOLD "threshold" [p!("M4 18h8V6h8")]
    GRADIENT_MAP "gradient-map" [rect!("4", "4", "16", "16", "2"), p!("M8 4v16M12 4v16M16 4v16M4 14h16")]
    SELECTIVE_COLOR "selective-color" [p!("M12 4a8 8 0 1 0 8 8h-8V4ZM15 3.8A8 8 0 0 1 20.2 9H15V3.8Z")]

    // Playback and media
    PLAY "play" [p!("M8 5.5v13l10.5-6.5L8 5.5Z")]
    PAUSE "pause" [p!("M8.5 5.5v13M15.5 5.5v13")]
    STOP "stop" [rect!("6", "6", "12", "12", "1.5")]
    RECORD "record" [circle!("12", "12", "6")]
    STEP_BACK "step-back" [p!("M18 6v12l-8.5-6L18 6ZM6 6v12")]
    STEP_FORWARD "step-forward" [p!("M6 6v12l8.5-6L6 6ZM18 6v12")]
    LOOP "loop" [p!("M4 11a5 5 0 0 1 5-5h9M15 3l3 3-3 3M20 13a5 5 0 0 1-5 5H6M9 15l-3 3 3 3")]
    KEYFRAME "keyframe" [p!("m12 5 7 7-7 7-7-7 7-7Z")]
    AUDIO "audio" [p!("M4 9.5h3.5L12 5.5v13l-4.5-4H4v-5ZM15.5 9a4.2 4.2 0 0 1 0 6M18 6.5a7.7 7.7 0 0 1 0 11")]
    CAMERA "camera" [p!("M4.5 7.5h3L9 5h6l1.5 2.5h3A1.5 1.5 0 0 1 21 9v8.5a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 17.5V9a1.5 1.5 0 0 1 1.5-1.5Z"), circle!("12", "13", "3.3")]
    LIGHT "light" [p!("M9 17.5h6M10 20.5h4M12 3.5a6 6 0 0 0-3.7 10.7c.5.5.7 1 .7 1.6v1.7h6v-1.7c0-.6.2-1.1.7-1.6A6 6 0 0 0 12 3.5Z")]

    // Pen input
    PRESSURE "pressure" [p!("M4 18.5c4-1 7-3.2 10-7.2L18.7 5M4 18.5c4 1 9 1 16-1.5"), circle!("19.5", "4.2", "1.2")]
    SYMMETRY "symmetry" [dashed!("M12 3v18", "2.5 2.5"), p!("M8.5 7 3.5 17h5V7ZM15.5 7l5 10h-5V7Z")]
    AIRBRUSH "airbrush" [p!("M3.5 19.5 12 11M10.5 9.5l4 4 4-4a2.8 2.8 0 0 0-4-4l-4 4ZM4 7h.01M6.5 4.5h.01M4.5 11h.01M8 7.5h.01M9.5 3.5h.01")]
    MAGNET "magnet" [p!("M5 4h4v8a3 3 0 0 0 6 0V4h4v8a7 7 0 0 1-14 0V4ZM5 8h4M15 8h4")]
}

#[cfg(test)]
mod tests {
    #[test]
    fn names_are_unique() {
        let mut names: Vec<&str> = super::ALL.iter().map(|i| i.name).collect();
        names.sort_unstable();
        let n = names.len();
        names.dedup();
        assert_eq!(n, names.len());
    }
}
