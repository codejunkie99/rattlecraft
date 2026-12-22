//! The built-in actions.
//!
//! The actions use command ids of the complete catalog. A size is an expression, so an action
//! gives the same look on a small and on a large document. An effect goes on a new layer above
//! the image, so the original layers stay.

use std::sync::{Arc, LazyLock};

use serde_json::{Value, json};

use super::model::{Action, ActionSet, COLORS, ID_IF, ID_LOOP, ID_STOP, Library, Step};

/// The built-in sets. They are not in the library of the user until the user loads them.
pub fn library() -> &'static Library {
    static LIBRARY: LazyLock<Library> =
        LazyLock::new(|| Library { sets: vec![web(), black_and_white(), photo_effects(), retouching(), frames(), production()] });
    &LIBRARY
}

const MULTIPLY: u32 = 4;
const SCREEN: u32 = 9;
const OVERLAY: u32 = 13;
const SOFT_LIGHT: u32 = 14;
const LINEAR_LIGHT: u32 = 17;

fn c(id: &str, params: Value) -> Step {
    Step::command(id, params)
}

/// A control step. The data is constant, and a test reads all of it.
fn control(id: &str, params: Value) -> Step {
    Step::from_parts(id, &params).unwrap_or_else(|_| Step::command(id, params))
}

fn list(steps: &[Step]) -> Value {
    Value::Array(steps.iter().map(Step::to_json).collect())
}

fn when(condition: &str, then: &[Step], otherwise: &[Step]) -> Step {
    control(ID_IF, json!({"condition": condition, "then": list(then), "else": list(otherwise)}))
}

fn action(name: &str, color: &str, steps: Vec<Step>) -> Action {
    let color = COLORS.iter().position(|c| *c == color).unwrap_or(0) as u8;
    Action { color, ..Action::new(name, steps) }
}

fn set(name: &str, actions: Vec<Action>) -> ActionSet {
    ActionSet { name: name.into(), actions }
}

/// Copies the visible image to a new layer, and gives it a name.
fn stamp(name: &str) -> Vec<Step> {
    vec![
        c("select.deselect", json!({})),
        c("edit.copyMerged", json!({})),
        c("edit.paste", json!({})),
        c("file.scripts.renameLayers", json!({"scope": "active", "pattern": name})),
    ]
}

/// An effect on a copy of the visible image.
fn effect(name: &str, color: &str, steps: Vec<Step>) -> Action {
    let mut all = stamp(name);
    all.extend(steps);
    action(name, color, all)
}

fn gray() -> Step {
    c("image.adjustments.blackAndWhite", json!({"direct": true}))
}

fn levels(in_black: u32, in_white: u32, out_black: u32, out_white: u32) -> Step {
    c(
        "image.adjustments.levels",
        json!({"in_black": in_black, "in_white": in_white, "gamma_x100": 100, "out_black": out_black, "out_white": out_white, "direct": true}),
    )
}

fn contrast(brightness: i32, contrast: i32) -> Step {
    c("image.adjustments.brightnessContrast", json!({"brightness": brightness, "contrast": contrast, "direct": true}))
}

fn colorize(hue: i32, saturation: i32) -> Step {
    c("image.adjustments.hueSaturation", json!({"hue": hue, "saturation": saturation, "lightness": 0, "colorize": true, "direct": true}))
}

fn vibrance(vibrance: i32, saturation: i32) -> Step {
    c("image.adjustments.vibrance", json!({"vibrance": vibrance, "saturation": saturation, "direct": true}))
}

fn vignette(strength: u32) -> Step {
    c("filter.lens.vignette", json!({"strength": strength}))
}

/// A length that is a part of the longest side, for example 1/50.
fn part_of_size(divisor: u32, min: u32, max: u32) -> Value {
    json!({"int": format!("clamp(max(doc.width, doc.height) / {divisor}, {min}, {max})")})
}

fn sharpen(radius: u32, amount: u32) -> Step {
    c("filter.sharpen.unsharpMask", json!({"radius": radius, "amount": amount}))
}

fn blend(mode: u32) -> Step {
    c("layer.setBlendMode", json!({"mode": mode}))
}

fn opacity(percent: u32) -> Step {
    c("layer.setOpacity", json!({"opacity": percent * 255 / 100}))
}

fn colors(foreground: &str, background: &str) -> Step {
    c("actions.setColors", json!({"foreground": foreground, "background": background}))
}

fn web() -> ActionSet {
    let flat_rgb = || c("file.scripts.conditionalModeChange", json!({"to": "RGB", "depth": 8, "flatten": true}));
    let copy = |pattern: &str, size: u32| {
        vec![
            c("file.scripts.fitImage", json!({"width": size, "height": size, "mode": "fit", "enlarge": false})),
            flat_rgb(),
            sharpen(1, 50),
            c("file.automate.exportCopy", json!({"pattern": pattern, "format": "jpg", "quality": 82})),
        ]
    };
    let social = |name: &str, w: u32, h: u32| {
        action(name, "blue", vec![c("file.scripts.fitImage", json!({"width": w, "height": h, "mode": "fill"})), flat_rgb(), sharpen(1, 40)])
    };
    set(
        "Web and Social Media",
        vec![
            action("Web Copy 2048 px", "green", copy("{doc.name}_web", 2048)),
            action("Thumbnail 256 px", "green", copy("{doc.name}_thumb", 256)),
            action(
                "Icon Sizes 1024 to 16 px",
                "green",
                vec![control(
                    ID_LOOP,
                    json!({"count": 7, "max": 7, "steps": list(&[c(
                        "file.automate.exportCopy",
                        json!({"pattern": "{doc.name}_{width}", "format": "png", "width": {"int": "1024 / pow(2, loop.index - 1)"}, "height": {"int": "1024 / pow(2, loop.index - 1)"}, "enlarge": true}),
                    )])}),
                )],
            ),
            social("Square Post 1080 x 1080", 1080, 1080),
            social("Portrait Post 1080 x 1350", 1080, 1350),
            social("Story 1080 x 1920", 1080, 1920),
            social("Link Preview 1200 x 630", 1200, 630),
            social("Video Thumbnail 1280 x 720", 1280, 720),
            social("Profile Header 1500 x 500", 1500, 500),
            social("Company Cover 1584 x 396", 1584, 396),
            social("Channel Banner 2560 x 1440", 2560, 1440),
        ],
    )
}

fn black_and_white() -> ActionSet {
    set(
        "Black and White",
        vec![
            effect("Classic Black and White", "gray", vec![gray(), c("image.adjustments.autoContrast", json!({}))]),
            effect("High Contrast Black and White", "gray", vec![gray(), levels(22, 232, 0, 255), contrast(0, 28)]),
            effect("Matte Black and White", "gray", vec![gray(), contrast(4, 10), levels(0, 255, 34, 236)]),
            effect(
                "Film Noir",
                "gray",
                vec![gray(), contrast(-10, 38), vignette(58), c("filter.noise.addNoise", json!({"amount": 14, "mono": true}))],
            ),
            effect("Sepia", "orange", vec![gray(), colorize(34, 28)]),
            effect("Cyanotype", "blue", vec![gray(), contrast(0, 14), colorize(212, 46)]),
            effect("Selenium Tone", "violet", vec![gray(), contrast(0, 12), colorize(286, 10)]),
            effect(
                "Newspaper Halftone",
                "gray",
                vec![gray(), contrast(6, 20), c("filter.stylize.halftone", json!({"cell": part_of_size(240, 4, 16)}))],
            ),
            effect(
                "Linocut",
                "gray",
                vec![gray(), c("filter.noise.median", json!({})), c("image.adjustments.threshold", json!({"level": 118, "direct": true}))],
            ),
        ],
    )
}

fn photo_effects() -> ActionSet {
    set(
        "Photo Effects",
        vec![
            effect("Vignette", "yellow", vec![vignette(38)]),
            effect(
                "Soft Glow",
                "yellow",
                vec![c("filter.blur.gaussianBlur", json!({"radius": part_of_size(80, 3, 40)})), blend(SCREEN), opacity(45)],
            ),
            effect("Orton Effect", "yellow", vec![c("filter.plugin.ortonGlow", json!({})), vignette(24)]),
            effect(
                "Cross Process",
                "green",
                vec![
                    c(
                        "image.adjustments.colorBalance",
                        json!({"shadows_r": -18, "shadows_g": 6, "shadows_b": 26, "mid_r": 6, "mid_g": 10, "mid_b": -12, "hi_r": 14, "hi_g": 12, "hi_b": -28, "direct": true}),
                    ),
                    contrast(0, 22),
                    vibrance(14, 8),
                ],
            ),
            effect(
                "Faded Film",
                "orange",
                vec![
                    vibrance(-24, -8),
                    levels(0, 255, 30, 238),
                    c("image.adjustments.photoFilter", json!({"density": 28, "direct": true})),
                    c("filter.noise.addNoise", json!({"amount": 8, "mono": true})),
                ],
            ),
            effect("Teal and Orange", "orange", vec![c("filter.plugin.tealOrange", json!({})), contrast(0, 8)]),
            effect(
                "Golden Hour",
                "orange",
                vec![c("image.adjustments.photoFilter", json!({"density": 58, "direct": true})), vibrance(18, 6), vignette(24)],
            ),
            effect(
                "Day for Night",
                "blue",
                vec![
                    c(
                        "image.adjustments.colorBalance",
                        json!({"shadows_r": -20, "shadows_g": -8, "shadows_b": 18, "mid_r": -24, "mid_g": -8, "mid_b": 22, "hi_r": -20, "hi_g": -6, "hi_b": 14, "direct": true}),
                    ),
                    vibrance(-12, -30),
                    levels(0, 255, 0, 150),
                    vignette(40),
                ],
            ),
            effect(
                "Miniature",
                "green",
                vec![
                    vibrance(20, 18),
                    contrast(4, 10),
                    c("filter.blur.tiltShift", json!({"focus": 55, "band": 22, "radius": part_of_size(200, 3, 16)})),
                ],
            ),
            effect("Clarity", "yellow", vec![c("filter.sharpen.unsharpMask", json!({"radius": part_of_size(60, 8, 60), "amount": 24}))]),
            effect(
                "Bright and Airy",
                "yellow",
                vec![c("image.adjustments.shadowsHighlights", json!({"shadows": 34, "highlights": 6})), contrast(14, -6), vibrance(10, -4)],
            ),
            effect(
                "Pop Art",
                "red",
                vec![
                    vibrance(40, 45),
                    c("image.adjustments.posterize", json!({"levels": 5, "direct": true})),
                    c("filter.stylize.halftone", json!({"cell": part_of_size(160, 5, 24)})),
                    blend(SOFT_LIGHT),
                ],
            ),
            effect(
                "Pencil Sketch",
                "gray",
                vec![c("filter.plugin.edgeSketch", json!({})), c("image.adjustments.desaturate", json!({"direct": true}))],
            ),
        ],
    )
}

fn retouching() -> ActionSet {
    let mut separation = stamp("Low Frequency");
    separation.push(c("filter.blur.gaussianBlur", json!({"radius": part_of_size(200, 3, 20)})));
    // The high layer is the mean of the image and the inverted low layer. This is
    // 128 + (image - low) / 2, and it never clips. Linear Light then gives the image again.
    separation.extend([
        c("edit.paste", json!({})),
        c("file.scripts.renameLayers", json!({"scope": "active", "pattern": "High Frequency"})),
        c("edit.paste", json!({})),
        c("filter.blur.gaussianBlur", json!({"radius": part_of_size(200, 3, 20)})),
        c("image.adjustments.invert", json!({"direct": true})),
        c("layer.setOpacity", json!({"opacity": 128})),
        c("layer.mergeDown", json!({})),
        blend(LINEAR_LIGHT),
    ]);
    set(
        "Retouching",
        vec![
            action("Frequency Separation", "violet", separation),
            action(
                "Dodge and Burn Layer",
                "violet",
                vec![
                    c("select.deselect", json!({})),
                    c("layer.new.layer", json!({"name": "Dodge and Burn"})),
                    colors("#808080", "#000000"),
                    c("edit.fill", json!({})),
                    blend(SOFT_LIGHT),
                    colors("#ffffff", "#000000"),
                ],
            ),
            effect(
                "High Pass Sharpening",
                "violet",
                vec![
                    c("filter.other.highPass", json!({"radius": part_of_size(700, 2, 8)})),
                    c("image.adjustments.desaturate", json!({"direct": true})),
                    blend(OVERLAY),
                ],
            ),
            effect(
                "Skin Smoothing Layer",
                "violet",
                vec![
                    c("filter.noise.median", json!({})),
                    c("filter.blur.gaussianBlur", json!({"radius": part_of_size(260, 2, 14)})),
                    opacity(45),
                    c("layer.layerMask.revealAll", json!({})),
                ],
            ),
            effect("Multiply to Darken", "violet", vec![blend(MULTIPLY), opacity(60)]),
            effect("Screen to Brighten", "violet", vec![blend(SCREEN), opacity(60)]),
        ],
    )
}

/// Makes the canvas larger and puts a color below the image. The values are expressions.
fn border(color: &str, width: &str, height: &str, ay: u32) -> Vec<Step> {
    vec![
        c("layer.flattenImage", json!({})),
        c("image.canvasSize", json!({"width": {"int": width}, "height": {"int": height}, "ax": 1, "ay": ay})),
        colors(color, "#ffffff"),
        c("layer.newFillLayer.solidColor", json!({})),
        c("layer.reorder", json!({"from": 1, "to": 0})),
        c("layer.flattenImage", json!({})),
    ]
}

fn frames() -> ActionSet {
    let even = |part: &str| {
        (
            format!("doc.width + 2 * round(max(doc.width, doc.height) * {part})"),
            format!("doc.height + 2 * round(max(doc.width, doc.height) * {part})"),
        )
    };
    let frame = |color: &str, part: &str| {
        let (w, h) = even(part);
        border(color, &w, &h, 1)
    };
    let join = |parts: Vec<Vec<Step>>| parts.into_iter().flatten().collect::<Vec<Step>>();
    let mut instant = border("#f7f4ec", "doc.width * 1.12", "doc.height + doc.width * 0.06", 2);
    instant.extend(border("#f7f4ec", "doc.width", "doc.height + doc.width * 0.2", 0));
    let mut shadow = stamp("Picture");
    let (w, h) = even("0.08");
    shadow.extend([
        c("layer.layerStyle.dropShadow", json!({})),
        c("image.canvasSize", json!({"width": {"int": w}, "height": {"int": h}, "ax": 1, "ay": 1})),
        colors("#ffffff", "#ffffff"),
        c("layer.newFillLayer.solidColor", json!({})),
        c("layer.reorder", json!({"from": {"expr": "doc.layers - 1"}, "to": 0})),
    ]);
    let mut copyright = c(
        "file.automate.watermark",
        json!({"text": "© {doc.name}", "position": "bottomRight", "size": 3, "opacity": 70, "color": "#ffffff", "shadow": true}),
    );
    copyright.dialog = true;
    set(
        "Frames and Marks",
        vec![
            action("White Frame", "yellow", frame("#ffffff", "0.04")),
            action("Black Frame", "yellow", frame("#111111", "0.04")),
            action("Gallery Frame", "yellow", join(vec![frame("#111111", "0.003"), frame("#ffffff", "0.06"), frame("#1c1c1c", "0.02")])),
            action("Instant Photo", "yellow", instant),
            action("Drop Shadow on White", "yellow", shadow),
            action("Copyright Text", "red", vec![copyright]),
            action(
                "Proof Pattern",
                "red",
                vec![c(
                    "file.automate.watermark",
                    json!({"text": "PROOF", "tile": true, "size": 6, "opacity": 18, "angle": -30, "color": "#ffffff", "shadow": true}),
                )],
            ),
        ],
    )
}

fn production() -> ActionSet {
    let message = |text: &str| control(ID_STOP, json!({"message": text, "allowContinue": true}));
    set(
        "Production",
        vec![
            action(
                "Prepare for Delivery",
                "green",
                vec![c("select.deselect", json!({})), c("file.scripts.conditionalModeChange", json!({"to": "RGB", "depth": 8, "flatten": true}))],
            ),
            action(
                "Fit to 2048 px",
                "green",
                vec![c("file.scripts.fitImage", json!({"width": 2048, "height": 2048, "mode": "fit", "enlarge": false}))],
            ),
            action("Turn to Landscape", "green", vec![when("doc.height > doc.width", &[c("image.imageRotation.90CW", json!({}))], &[])]),
            action(
                "Bleed 3 mm",
                "green",
                vec![c(
                    "image.canvasSize",
                    json!({"width": {"int": "doc.width + 2 * round(3 / 25.4 * doc.ppi)"}, "height": {"int": "doc.height + 2 * round(3 / 25.4 * doc.ppi)"}, "ax": 1, "ay": 1}),
                )],
            ),
            action(
                "Check Size for A4 Print",
                "red",
                vec![when(
                    "max(doc.width, doc.height) < 3508 or min(doc.width, doc.height) < 2480",
                    &[message("The image is too small for an A4 page at 300 pixels per inch. It needs 3508 x 2480 pixels.")],
                    &[message("The image is large enough for an A4 page at 300 pixels per inch.")],
                )],
            ),
            action(
                "Clean Up Layers",
                "green",
                vec![
                    c("file.scripts.deleteAllEmptyLayers", json!({})),
                    c("file.scripts.renameLayers", json!({"scope": "all", "pattern": "{index:02} {trim(layer.name)}"})),
                ],
            ),
        ],
    )
}

/// The steps of a built-in action in an `Arc`, for the UI.
pub fn steps_of(set: &str, action: &str) -> Option<Arc<Vec<Step>>> {
    let at = library().find(Some(set), action)?;
    Some(library().get(at)?.steps.clone())
}
