//! The list of tools: name, key, icon, help text and group. The tool rail, the shortcuts and the status bar read it.

use rune::{Cursor, Icon};

use crate::ui::icons;

macro_rules! tools {
    ($($group:ident { $($id:ident $name:literal $key:literal $icon:ident $cursor:ident $hint:literal),+ $(,)? })+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Tool { $($($id),+),+ }

        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Group { $($group),+ }

        pub const GROUPS: &[(Group, &[Tool])] = &[$((Group::$group, &[$(Tool::$id),+])),+];

        impl Tool {
            pub fn name(self) -> &'static str {
                match self { $($(Tool::$id => $name),+),+ }
            }

            /// The key without modifiers that selects the tool. Empty if there is none.
            pub fn key(self) -> &'static str {
                match self { $($(Tool::$id => $key),+),+ }
            }

            pub fn icon(self) -> &'static Icon {
                match self { $($(Tool::$id => &icons::$icon),+),+ }
            }

            pub fn cursor(self) -> Cursor {
                match self { $($(Tool::$id => Cursor::$cursor),+),+ }
            }

            pub fn hint(self) -> &'static str {
                match self { $($(Tool::$id => $hint),+),+ }
            }

            pub fn group(self) -> Group {
                match self { $($(Tool::$id => Group::$group),+),+ }
            }
        }
    };
}

tools! {
    Move {
        Move "Move" "v" MOVE Default "Drag to move the layer. Guides and other layers attract the edges.",
        Artboard "Artboard" "v" ARTBOARD Crosshair "Drag to make an artboard. Press an artboard to select it.",
    }
    Marquee {
        RectMarquee "Rectangular Marquee" "m" MARQUEE Crosshair "Drag to select a rectangle.",
        EllipseMarquee "Elliptical Marquee" "m" ELLIPSE_MARQUEE Crosshair "Drag to select an ellipse.",
    }
    Lasso {
        Lasso "Lasso" "l" LASSO Crosshair "Drag around an area to select it.",
        PolyLasso "Polygonal Lasso" "l" POLY_LASSO Crosshair "Press for each corner. Press the first corner to close the shape.",
        MagneticLasso "Magnetic Lasso" "l" MAGNETIC_LASSO Crosshair "Drag along an edge. The line follows the strongest edge.",
    }
    SmartSelect {
        ObjectSelect "Object Selection" "w" OBJECT_SELECT Crosshair "Drag a box around an object to select it.",
        QuickSelect "Quick Selection" "w" QUICK_SELECT Crosshair "Paint over an area. The selection grows to its edges.",
        MagicWand "Magic Wand" "w" WAND Crosshair "Press a color to select similar pixels.",
    }
    Crop {
        Crop "Crop" "c" CROP Crosshair "Drag the frame, then press Enter to crop.",
        Slice "Slice" "c" SLICE Crosshair "Drag to make a slice for export.",
    }
    Sample {
        Eyedropper "Eyedropper" "i" EYEDROPPER Crosshair "Press to take the color of a pixel.",
        Ruler "Ruler" "i" RULER Crosshair "Drag to measure a distance and an angle.",
        Count "Count" "i" COUNT Crosshair "Press to put a number on the picture.",
        Note "Note" "i" NOTE Crosshair "Press to add a note.",
    }
    Heal {
        SpotHeal "Spot Healing Brush" "j" HEAL_SPOT Crosshair "Paint over a defect to remove it.",
        HealBrush "Healing Brush" "j" HEAL_BRUSH Crosshair "Set a source point, then paint. Color and light adapt to the target.",
        Patch "Patch" "j" PATCH Crosshair "Drag a selection to the area that replaces it.",
        RedEye "Red Eye" "j" RED_EYE Crosshair "Press a red pupil to correct it.",
    }
    Paint {
        Brush "Brush" "b" BRUSH Crosshair "Drag to paint.",
        Pencil "Pencil" "b" PENCIL Crosshair "Drag to draw lines with hard edges.",
        ColorReplace "Color Replacement" "b" COLOR_REPLACE Crosshair "Paint to change the hue. The light stays the same.",
        MixerBrush "Mixer Brush" "b" MIXER_BRUSH Crosshair "Paint with wet color that mixes with the picture.",
    }
    Stamp {
        CloneStamp "Clone Stamp" "s" STAMP Crosshair "Set a source point, then paint a copy of it.",
        PatternStamp "Pattern Stamp" "s" PATTERN Crosshair "Paint with the active pattern.",
    }
    HistoryPaint {
        HistoryBrush "History Brush" "y" HISTORY_BRUSH Crosshair "Paint to bring back an earlier state.",
        ArtHistory "Art History Brush" "y" ART_HISTORY Crosshair "Paint an earlier state with short strokes.",
    }
    Erase {
        Eraser "Eraser" "e" ERASER Crosshair "Drag to remove pixels.",
        BackgroundEraser "Background Eraser" "e" CUTOUT Crosshair "Drag along an edge. Only the color under the center is removed.",
        MagicEraser "Magic Eraser" "e" MAGIC_ERASER Crosshair "Press a color to remove similar pixels.",
    }
    Fill {
        Gradient "Gradient" "g" GRADIENT Crosshair "Drag from the start to the end of the gradient.",
        Bucket "Paint Bucket" "g" BUCKET Crosshair "Press an area to fill it.",
    }
    Focus {
        Blur "Blur" "r" BLUR Crosshair "Drag to make details softer.",
        Sharpen "Sharpen" "r" SHARPEN Crosshair "Drag to make edges clearer.",
        Smudge "Smudge" "r" SMUDGE Crosshair "Drag to move color like wet paint.",
    }
    Tone {
        Dodge "Dodge" "o" DODGE Crosshair "Drag to make an area lighter.",
        Burn "Burn" "o" BURN Crosshair "Drag to make an area darker.",
        Sponge "Sponge" "o" SPONGE Crosshair "Drag to change the saturation.",
    }
    Pen {
        Pen "Pen" "p" PEN Crosshair "Press for a corner, drag for a curve. Press the first point to close the path.",
        FreePen "Freeform Pen" "p" PRESSURE Crosshair "Draw a path by hand.",
    }
    Type {
        Type "Type" "t" TYPE Text "Press to type a line. Drag to make a text box.",
        VerticalType "Vertical Type" "t" TYPE_VERTICAL Text "Press to type from top to bottom.",
    }
    PathSelect {
        PathSelect "Path Selection" "a" PATH_SELECT Default "Press a path to select it. Drag to move it.",
        DirectSelect "Direct Selection" "a" DIRECT_SELECT Default "Drag points and handles.",
    }
    Shape {
        Rectangle "Rectangle" "u" RECT Crosshair "Drag to draw a rectangle.",
        Ellipse "Ellipse" "u" ELLIPSE Crosshair "Drag to draw an ellipse.",
        Triangle "Triangle" "u" TRIANGLE Crosshair "Drag to draw a triangle.",
        Polygon "Polygon" "u" POLYGON Crosshair "Drag to draw a polygon.",
        Star "Star" "u" STAR Crosshair "Drag to draw a star.",
        Line "Line" "u" LINE Crosshair "Drag to draw a line.",
    }
    Scene {
        Scene "3D Object" "k" CUBE Grab "Drag to turn the object.",
    }
    Hand {
        Hand "Hand" "h" HAND Grab "Drag to move the view.",
    }
    Zoom {
        Zoom "Zoom" "z" ZOOM ZoomIn "Press to zoom in.",
    }
}

/// A thin gap in the rail goes before these groups.
pub const RAIL_GAPS: &[Group] = &[Group::Crop, Group::Heal, Group::Pen, Group::Scene, Group::Hand];

impl Tool {
    /// Tools that paint with a round tip. They show the tip under the pointer.
    pub fn has_tip(self) -> bool {
        matches!(
            self.group(),
            Group::Heal | Group::Paint | Group::Stamp | Group::HistoryPaint | Group::Focus | Group::Tone
        ) && self != Tool::Patch
            || matches!(self, Tool::Eraser | Tool::BackgroundEraser | Tool::QuickSelect)
    }

    pub fn all() -> impl Iterator<Item = Tool> {
        GROUPS.iter().flat_map(|(_, t)| t.iter().copied())
    }
}

impl Group {
    pub fn tools(self) -> &'static [Tool] {
        GROUPS.iter().find(|(g, _)| *g == self).map_or(&[], |(_, t)| t)
    }

    pub fn index(self) -> usize {
        self as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_key_belongs_to_one_group() {
        for (group, tools) in GROUPS {
            for t in *tools {
                assert_eq!(t.group(), *group);
                assert_eq!(t.key(), tools[0].key(), "{}", t.name());
                assert!(t.hint().ends_with('.'), "{}", t.name());
            }
            for (other, other_tools) in GROUPS {
                assert!(other == group || other_tools[0].key() != tools[0].key(), "{group:?} and {other:?} use the same key");
            }
        }
        assert_eq!(GROUPS[Group::Zoom.index()].0, Group::Zoom);
    }
}
