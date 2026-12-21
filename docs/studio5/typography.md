# Typography

## Purpose

The typography area makes and changes type layers. The text of a type layer stays editable after a
change of style, a warp or a transform. The code is in `rust-engine/src/studio5/typography/`.

| File | Contents |
| --- | --- |
| `unicode.rs`, `unicode_tables.rs`, `unicode_tables.pl` | Character properties, grapheme clusters, words, normalization. The Perl script makes the tables |
| `bidi.rs` | Text in two directions (UAX 9) |
| `linebreak.rs` | Line breaks (UAX 14) with rules for Japanese |
| `hyphen.rs` | Break points in English words, with a short list of patterns |
| `reader.rs`, `fonts.rs` | Font files, font library, search for a font, fallback fonts |
| `otl.rs`, `shape.rs` | OpenType layout (`GSUB`, `GPOS`, `GDEF`, `kern`) and shaping |
| `model.rs` | The content of a type layer: text, style ranges, paragraph styles, box, transform, warp |
| `layout.rs` | Lines, justification, positions of glyphs, caret, selection |
| `color.rs` | Color glyphs: `COLR` versions 0 and 1 with `CPAL`, pictures from `sbix` and `CBDT` |
| `render.rs` | Outlines, warp, text on a path, anti-aliasing |
| `mod.rs` | Commands and session state |

## Commands

All commands that change a type layer accept `layerId`. Without it, they use the active layer.
Positions in the text (`start`, `end`, `index`) count Unicode characters from 0.

| Id | Parameters (range, default) | Result |
| --- | --- | --- |
| `type.new` | `text` ("RattleCraft"), `x`, `y` (-30000 to 30000, 1/6 of the width and 1/3 of the height: top left of the text), `vertical` (false), `size` (0.1 to 5000, 42), `width`, `height` (1 to 100000, none: point text), `antiAlias`, all style keys | Layer data |
| `type.edit` | `text`, `start`, `end` (default: all text; with `start` only: an insertion), `width`, `height` (`null` removes the box), `x`, `y` (position of the text origin), `continueEdit` (false) | Layer data |
| `type.setStyle` | `start`, `end` (default: all text), `antiAlias` (`none`, `sharp`, `crisp`, `strong`, `smooth`), all style keys, `continueEdit` (false) | Layer data |
| `type.findReplace` | `find` (mandatory), `replace` (""), `caseSensitive` (true), `wholeWord` (false), `allLayers` (true) | `replaced`, `layers` |
| `type.changeCase` | `mode` (`upper`, `lower`, `title`, `sentence`, `toggle`; `upper`), `start`, `end` | Layer data |
| `type.warp` | `kind` or `style` (15 styles or `none`; `arc`), `bend` (-100 to 100, 45), `horizontal`, `vertical` (-100 to 100, 0), `verticalAxis` (false) | Layer data, `kind`, `editable` |
| `type.onPath` | `text` ("RATTLE CRAFT"), `size` (28), `start` (0 to 100 % of the path, 0), `flip` (false), style keys. The active path is mandatory | Layer data |
| `type.transform` | `moveX`, `moveY` (-30000 to 30000, 0), `scaleX`, `scaleY` (-10000 to 10000 %, 100, not 0), `rotate` (-360 to 360, 0), `skew` (-89 to 89, 0) | Layer data |
| `type.orientation.horizontal`, `type.orientation.vertical` | none | Layer data |
| `type.rasterize` | none | `layer_id`, `width`, `height` |
| `type.convertToShape` | none | `layer_id`, `paths`, `colors` |
| `type.createWorkPath` | none | `paths`, `firstPath` |
| `type.mask` | The parameters of `type.new` | `selectedPixels`, `bounds` |
| `type.info` | `index` (caret), `hitX`, `hitY` (document point), `start`, `end` (selection) | Layer data, text, ranges, paragraphs, lines, `caret`, `hit`, `selection` |
| `type.listFonts` | `system` (true) | `families`, `count` |
| `type.loadFont` | `path` (mandatory), `embed` (true) | `loaded`, `count` |
| `type.matchFont` | `text` (mandatory: the letters in the selection), `count` (1 to 100, 10) | `fonts` with `score` (1 is equal), `compared` |
| `type.pasteLoremIpsum` | `paragraphs` (1 to 20, 1), `start` (end of the text) | Layer data |
| `type.saveStylePreset` | `name` ("Style 1"), `start` (0) | `name`, `character`, `paragraph` |
| `type.applyStylePreset` | `name` ("Style 1"), `part` (`character`, `paragraph`, `both`; `both`), `start`, `end` | Layer data |

"Layer data" is `ok`, `layer_id`, `characters`, `lines`, `bounds` (document pixels), `overflowAt`,
`missingFonts`, `missingCharacters` and `limitedScripts`.

Character style keys: `family`, `style`, `size`, `leading` (`null` or `"auto"` is automatic),
`tracking`, `manualKerning` (1/1000 em), `kerning` (`metric`, `none`), `scaleX`, `scaleY` (percent),
`baselineShift`, `color`, `fauxBold`, `fauxItalic`, `caps` (`normal`, `all`, `small`), `position`
(`normal`, `superscript`, `subscript`), `underline`, `strikethrough`, `language`, `features` (for
example `{"liga": 0, "ss01": 1}`), `axes` (for example `{"wght": 650}`), and for vertical
text `upright` (false: letters are turned by 90 degrees) and `tateChuYoko` (false: a short group of
digits in one place). The older key `font`
(`medium`, `semibold`, `mono`) also works.

Paragraph style keys: `align` (`left`, `center`, `right`, `justifyLeft`, `justifyCenter`,
`justifyRight`, `justifyAll`), `indentLeft`, `indentRight`, `indentFirst`, `spaceBefore`,
`spaceAfter`, `autoLeading` (percent, 120), `direction` (`auto`, `ltr`, `rtl`), `composer`
(`everyLine`, `singleLine`), `kinsoku` (`none`, `weak`, `strict`), `hanging` (false),
`hyphenate` (false, for text with an English `language`), `tabs`.

A command that changes text adds one undo step. Calls of the same command with `continueEdit` that
follow each other and change the same layer make one undo step together. The first call of the
series also needs `continueEdit`. A call without it, another undo step, an undo and
`session.end_merge()` end the series.

## Session state

`session.v5.typography` has the models of the type layers by layer id, the style presets, the fonts
that the user opened and the fonts of the project file. `session.type_specs` has a simple copy of
each model for older code.

The base undo history restores the pixels and `type_specs`, but not the models. For this reason the
state keeps the last 40 versions of each model. `model_of` selects the version with the same pixels
and the same copy. When older code changes the copy, the changed values go into the model. A layer
without a model gets one from its copy, with kerning and contextual forms off, as in the old
renderer.

Functions for the UI: `model_of(session, id)`, `layout_of(session, id)`, `redraw(session, id)`, `Layout::caret`,
`Layout::caret_line` (for both
orientations), `Layout::hit`, `Layout::selection`, `Layout::line_of`, `Layout::bounds`, `to_document`, `to_text`,
`transform_model`, and in `unicode.rs` `next_grapheme`, `previous_grapheme`, `next_word`,
`previous_word` and `word_at`.

## Vertical text

The lines are columns from right to left. Characters follow the property Vertical_Orientation (UAX 50):
Japanese, Chinese and Korean characters are upright, and Latin letters are turned to the right. The
fonts give other glyphs with `vert`, or `vrt2` when `vert` is missing, and distances with `vmtx` and
`VORG`. The height of the text box is the length of a column. `left`, `right` and `baseline` in the
result `lineList` are positions along and across the column.

## Color glyphs

A glyph with `COLR` data uses palette 0. The palette number 0xFFFF is the text color. A picture from
`sbix` or `CBDT` uses the largest size of the font. PNG pictures and 32-bit pictures are supported.
`type.convertToShape` and `type.createWorkPath` use the outline of a color glyph, and give an error for
pictures.

## File formats

- The project chunk `typography` is JSON with the models and the presets. The chunks `font1`,
  `font2` and more are font files. A font goes into the project only when a layer uses it, the
  option `embed` was on, and `fsType` in the font permits editable documents.
- Fonts: `.ttf`, `.otf`, `.ttc` and `.otc`. Web fonts (WOFF) are not supported.
- A PSD writer can map `TextModel` to the `TySh` data: `text`, `spans` (length and style of each
  range), `paragraphs`, `width` and `height` of the box, `transform` (six values), `anti_alias` and
  `warp` have the same meaning there.

## Checks

These checks ran:

- 14 unit tests for `unicode.rs`, `bidi.rs` and `linebreak.rs` passed.
- A comparison with ICU 74 used 40,000 random strings for each subject. Bidirectional levels had 2
  differences. FriBidi agrees with the engine in the first one. In the second one, ICU and FriBidi
  give another level for a PDI without its isolate inside an override. Grapheme clusters had no
  difference. Line breaks had 19 differences, and words had 2,179. Changes after this comparison
  add rules for Hebrew. The comparison did not run again after the changes.

This page has no result for the unit tests in `tests.rs` and `hyphen.rs`. The code for vertical text
and color glyphs, with its tests, was not compiled when this page was written. There is no test for
pictures from `sbix` and `CBDT`, and no comparison of the shaping with HarfBuzz.

## Performance

There is no measurement yet. The test `ten_thousand_words_in_200_ms` measures the layout of 10,000
words in a release build: `cargo test --release ten_thousand_words -- --ignored --nocapture`.

## Limits

- Not available: optical kerning, text in a shape, limits for the space
  between words and letters, tabs other than left tabs, a separate anti-aliasing for a range,
  web fonts. Text on a path cannot be vertical.
- With a warp, the colors of a gradient in a glyph follow the warp only approximately.
- Hyphenation is for English only. The list of patterns is short, so it finds fewer break points than
  a dictionary and can give a wrong one.
- Text on a path has a start position and a side. It has no end position and only one orientation.
- The warp curves are not equal to the curves of Photoshop.
- `type.matchFont` does not recognize letters. The caller gives the text.
- `type.convertToShape` makes a fill layer with a layer mask in the color of the first letter, and
  adds the outlines to the paths. Undo removes the layer, but the paths stay.
- Scripts that are not correct: Indic scripts, Khmer, Myanmar, Tibetan and Mongolian, and some forms
  of Syriac. Thai has no line breaks between words. The result `limitedScripts` names them.
