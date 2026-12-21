//! The preset library of the application: swatches, gradients and patterns in named groups.
//!
//! The library is an application setting: undo and a new document do not change it. The
//! session keeps flat copies of the lists for the panels, see [`sync`].

use std::sync::{Arc, OnceLock};

use super::colors::SwatchColor;
use super::gradients::{Gradient, Kind as GradientKind, Stop, StopColor, ToolColors};
use super::patterns::{self, Pattern};
use super::swatches::{Swatch, SwatchKind};
use crate::formats_pro::{GradientPreset, PatternPreset};
use crate::rt_core::color::Rgba8;
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;

/// Something in the library that has a name.
pub trait Named: Clone + PartialEq {
    fn name(&self) -> &str;
    fn set_name(&mut self, name: String);
}

macro_rules! named {
    ($($t:ty),+) => {$(impl Named for $t {
        fn name(&self) -> &str {
            &self.name
        }
        fn set_name(&mut self, name: String) {
            self.name = name;
        }
    })+};
}
named!(Swatch, Gradient, Pattern);

#[derive(Clone, Debug, PartialEq)]
pub struct Group<T> {
    pub name: String,
    pub items: Vec<T>,
}

/// Groups in the order of the panel. The index of an item counts through all groups.
#[derive(Clone, Debug, PartialEq)]
pub struct Shelf<T> {
    pub groups: Vec<Group<T>>,
}

/// The largest number of items of one kind.
const MAX_ITEMS: usize = 20_000;

impl<T: Named> Shelf<T> {
    pub fn len(&self) -> usize {
        self.groups.iter().map(|g| g.items.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.groups.iter().flat_map(|g| &g.items)
    }

    /// The group and the position in the group of an item.
    pub fn locate(&self, index: usize) -> Option<(usize, usize)> {
        let mut left = index;
        for (g, group) in self.groups.iter().enumerate() {
            if left < group.items.len() {
                return Some((g, left));
            }
            left -= group.items.len();
        }
        None
    }

    pub fn get(&self, index: usize) -> Option<&T> {
        self.locate(index).map(|(g, i)| &self.groups[g].items[i])
    }

    pub fn group_index(&self, name: &str) -> Option<usize> {
        self.groups.iter().position(|g| g.name == name)
    }

    /// Adds items at the end of a group. Makes the group if it does not exist.
    pub fn add(&mut self, group: &str, items: Vec<T>) -> Result<(), String> {
        if self.len() + items.len() > MAX_ITEMS {
            return Err(format!("The library holds at most {MAX_ITEMS} items of one kind"));
        }
        match self.group_index(group) {
            Some(g) => self.groups[g].items.extend(items),
            None => self.groups.push(Group { name: group.to_string(), items }),
        }
        Ok(())
    }

    pub fn remove(&mut self, index: usize) -> Option<T> {
        let (g, i) = self.locate(index)?;
        Some(self.groups[g].items.remove(i))
    }

    /// Moves an item in front of position `to` of a group. Without a group, `to` counts
    /// through all groups.
    pub fn relocate(&mut self, index: usize, group: Option<&str>, to: usize) -> Result<(), String> {
        let (g, i) = self.locate(index).ok_or_else(|| format!("There is no item {index}"))?;
        let target = match group {
            Some(name) => self.group_index(name).ok_or_else(|| format!("There is no group \"{name}\""))?,
            None => self.locate(to.min(self.len() - 1)).map_or(g, |(t, _)| t),
        };
        let place = match group {
            Some(_) => to,
            None => self.locate(to.min(self.len() - 1)).map_or(0, |(_, p)| p),
        };
        let item = self.groups[g].items.remove(i);
        let list = &mut self.groups[target].items;
        list.insert(place.min(list.len()), item);
        Ok(())
    }

    /// Takes over entries that other code added to the flat list of the session. `same`
    /// compares an entry with an item, and `make` turns a new entry into an item.
    fn adopt<E>(&mut self, flat: &[E], same: impl Fn(&E, &T) -> bool, make: impl Fn(&E) -> Option<T>) -> bool {
        let known = self.iter().zip(flat).take_while(|(item, e)| same(e, item)).count();
        let new: Vec<T> = flat[known..].iter().filter(|e| !self.iter().any(|item| same(e, item))).filter_map(make).collect();
        let found = !new.is_empty();
        if found {
            let room = MAX_ITEMS.saturating_sub(self.len());
            let _ = self.add(OWN_GROUP, new.into_iter().take(room).collect());
        }
        found
    }
}

/// The group for presets that the person adds without the name of a group.
pub const OWN_GROUP: &str = "My presets";

#[derive(Clone, Debug, PartialEq)]
pub struct Library {
    pub swatches: Shelf<Swatch>,
    pub gradients: Shelf<Gradient>,
    pub patterns: Shelf<Pattern>,
}

impl Library {
    /// The library of a new installation. All sessions share one copy.
    pub fn built_in() -> Arc<Library> {
        static LIBRARY: OnceLock<Arc<Library>> = OnceLock::new();
        LIBRARY
            .get_or_init(|| {
                Arc::new(Library {
                    swatches: Shelf { groups: swatch_groups() },
                    gradients: Shelf { groups: gradient_groups() },
                    patterns: Shelf { groups: patterns::built_in().into_iter().map(|(name, items)| Group { name: name.into(), items }).collect() },
                })
            })
            .clone()
    }

    pub fn swatch_thumbnail(&self, index: usize, w: u32, h: u32) -> Option<Surface> {
        let [r, g, b] = self.swatches.get(index)?.color.to_rgb8();
        Some(Surface::new(w, h, Rgba8::new(r, g, b, 255)))
    }

    pub fn gradient_thumbnail(&self, index: usize, w: u32, h: u32, tools: &ToolColors) -> Option<Surface> {
        Some(self.gradients.get(index)?.thumbnail(w, h, tools))
    }

    pub fn pattern_thumbnail(&self, index: usize, w: u32, h: u32) -> Option<Surface> {
        Some(self.patterns.get(index)?.thumbnail(w, h))
    }
}

/// The library and the flat lists of the session before [`sync`] changed them.
pub struct Before {
    library: Arc<Library>,
    swatches: Vec<(String, Rgba8)>,
    gradients: Vec<GradientPreset>,
    patterns: Vec<PatternPreset>,
}

impl Before {
    /// Takes the change back. A command that fails must not change the session.
    pub fn restore(self, session: &mut StudioSession) {
        session.v5.formats.library = self.library;
        session.swatches = self.swatches;
        session.gradients = self.gradients;
        session.patterns = self.patterns;
    }
}

/// Makes the library and the flat lists of the session agree. The color picker and other
/// areas add entries to the flat lists, and this function puts them into the library.
/// Call it one time after the start, so that the panels show the built-in presets.
/// The result has the old values. `None` means that the lists did agree already.
pub fn sync(session: &mut StudioSession) -> Option<Before> {
    let mut library = session.v5.formats.library.clone();
    let tools = ToolColors::new(session.foreground, session.background);
    let same_color = |e: &(String, Rgba8), s: &Swatch| e.0 == s.name && s.color.to_rgb8() == [e.1.r, e.1.g, e.1.b];
    let flat_ok = |l: &Library| {
        l.swatches.len() == session.swatches.len()
            && l.gradients.len() == session.gradients.len()
            && l.patterns.len() == session.patterns.len()
            && l.swatches.iter().zip(&session.swatches).all(|(s, e)| same_color(e, s))
            && l.gradients.iter().zip(&session.gradients).all(|(s, e)| s.name == e.name)
            && l.patterns.iter().zip(&session.patterns).all(|(s, e)| s.name == e.name && s.tile.data == e.pixels)
    };
    if flat_ok(&library) {
        return None;
    }
    let lib = Arc::make_mut(&mut library);
    lib.swatches.adopt(&session.swatches, same_color, |e| Some(Swatch::new(e.0.clone(), SwatchColor::from_rgb8([e.1.r, e.1.g, e.1.b]))));
    // The colors of a gradient can depend on the tool colors, so only the name decides.
    lib.gradients.adopt(&session.gradients, |e, g| e.name == g.name, |e| (!e.stops.is_empty()).then(|| Gradient::from_preset(e)));
    lib.patterns.adopt(&session.patterns, |e, p| e.name == p.name && e.pixels == p.tile.data, Pattern::from_preset);
    let before = Before {
        library: std::mem::replace(&mut session.v5.formats.library, library),
        swatches: std::mem::take(&mut session.swatches),
        gradients: std::mem::take(&mut session.gradients),
        patterns: std::mem::take(&mut session.patterns),
    };
    mirror(session, &tools);
    Some(before)
}

/// Copies the library to the flat lists of the session.
pub fn mirror(session: &mut StudioSession, tools: &ToolColors) {
    let lib = session.v5.formats.library.clone();
    session.swatches = lib
        .swatches
        .iter()
        .map(|s| {
            let [r, g, b] = s.color.to_rgb8();
            (s.name.clone(), Rgba8::new(r, g, b, 255))
        })
        .collect();
    session.gradients = lib.gradients.iter().map(|g| g.to_preset(tools)).collect();
    session.patterns = lib.patterns.iter().map(Pattern::to_preset).collect();
}

// ---- Built-in swatches -------------------------------------------------------------------

/// The color names of CSS Color Module Level 4.
const WEB: &str = "aliceblue f0f8ff antiquewhite faebd7 aqua 00ffff aquamarine 7fffd4 azure f0ffff beige f5f5dc bisque ffe4c4 black 000000 \
blanchedalmond ffebcd blue 0000ff blueviolet 8a2be2 brown a52a2a burlywood deb887 cadetblue 5f9ea0 chartreuse 7fff00 chocolate d2691e coral ff7f50 \
cornflowerblue 6495ed cornsilk fff8dc crimson dc143c cyan 00ffff darkblue 00008b darkcyan 008b8b darkgoldenrod b8860b darkgray a9a9a9 darkgreen 006400 \
darkkhaki bdb76b darkmagenta 8b008b darkolivegreen 556b2f darkorange ff8c00 darkorchid 9932cc darkred 8b0000 darksalmon e9967a darkseagreen 8fbc8f \
darkslateblue 483d8b darkslategray 2f4f4f darkturquoise 00ced1 darkviolet 9400d3 deeppink ff1493 deepskyblue 00bfff dimgray 696969 dodgerblue 1e90ff \
firebrick b22222 floralwhite fffaf0 forestgreen 228b22 fuchsia ff00ff gainsboro dcdcdc ghostwhite f8f8ff gold ffd700 goldenrod daa520 gray 808080 \
green 008000 greenyellow adff2f honeydew f0fff0 hotpink ff69b4 indianred cd5c5c indigo 4b0082 ivory fffff0 khaki f0e68c lavender e6e6fa \
lavenderblush fff0f5 lawngreen 7cfc00 lemonchiffon fffacd lightblue add8e6 lightcoral f08080 lightcyan e0ffff lightgoldenrodyellow fafad2 \
lightgray d3d3d3 lightgreen 90ee90 lightpink ffb6c1 lightsalmon ffa07a lightseagreen 20b2aa lightskyblue 87cefa lightslategray 778899 \
lightsteelblue b0c4de lightyellow ffffe0 lime 00ff00 limegreen 32cd32 linen faf0e6 magenta ff00ff maroon 800000 mediumaquamarine 66cdaa \
mediumblue 0000cd mediumorchid ba55d3 mediumpurple 9370db mediumseagreen 3cb371 mediumslateblue 7b68ee mediumspringgreen 00fa9a \
mediumturquoise 48d1cc mediumvioletred c71585 midnightblue 191970 mintcream f5fffa mistyrose ffe4e1 moccasin ffe4b5 navajowhite ffdead navy 000080 \
oldlace fdf5e6 olive 808000 olivedrab 6b8e23 orange ffa500 orangered ff4500 orchid da70d6 palegoldenrod eee8aa palegreen 98fb98 paleturquoise afeeee \
palevioletred db7093 papayawhip ffefd5 peachpuff ffdab9 peru cd853f pink ffc0cb plum dda0dd powderblue b0e0e6 purple 800080 rebeccapurple 663399 \
red ff0000 rosybrown bc8f8f royalblue 4169e1 saddlebrown 8b4513 salmon fa8072 sandybrown f4a460 seagreen 2e8b57 seashell fff5ee sienna a0522d \
silver c0c0c0 skyblue 87ceeb slateblue 6a5acd slategray 708090 snow fffafa springgreen 00ff7f steelblue 4682b4 tan d2b48c teal 008080 thistle d8bfd8 \
tomato ff6347 turquoise 40e0d0 violet ee82ee wheat f5deb3 white ffffff whitesmoke f5f5f5 yellow ffff00 yellowgreen 9acd32";

/// Groups as `name: color name=hex, ...`.
const NAMED: &[(&str, &str)] = &[
    (
        "Skin",
        "Porcelain=fbe8dc, Ivory=f8dcc8, Shell=f5d0b5, Rose Beige=efc3a4, Sand=e8b48f, Warm Beige=e0a67e, Peach=dc9d76, Honey=d08f64, \
Golden=c98452, Almond=bd7a4c, Caramel=b06d40, Amber=a3623a, Chestnut=935533, Bronze=86492b, Cocoa=754026, Walnut=653622, Mocha=562d1d, \
Espresso=472418, Umber=3a1d14, Ebony=2d1711",
    ),
    (
        "Metal",
        "Gold=d4af37, Bright Gold=f3d26b, White Gold=e9e1c5, Rose Gold=c98d7e, Silver=c0c4c8, Polished Silver=e6e9ec, Platinum=d9d8d4, \
Steel=8a939b, Dark Steel=4c555d, Iron=5e5a57, Aluminum=b8bdc1, Titanium=8b8782, Copper=b87333, Brass=b5a042, Bronze=9c6b34, Chrome=dbe3ea",
    ),
    (
        "Pastel",
        "Blush=fbd5d9, Rose=f7c1cc, Coral=fbc4b4, Apricot=fdd5b1, Peach=fde2c8, Butter=fdf0b5, Lemon=fbf7c5, Lime=e6f5bf, Pistachio=d3efc0, \
Mint=c3edd0, Seafoam=c1eedd, Aqua=c0ecec, Ice=cdeef8, Sky=c2e2fa, Powder=c5d6f7, Periwinkle=cbccf8, Lavender=d9caf7, Lilac=e6cbf4, Orchid=f0cbee, \
Pink=f9cbe3, Cream=fbf3e4, Linen=f1e7da, Pearl=eceaf0, Cloud=e4e9ee",
    ),
    (
        "Accessible: Okabe-Ito",
        "Black=000000, Orange=e69f00, Sky Blue=56b4e9, Bluish Green=009e73, Yellow=f0e442, Blue=0072b2, Vermilion=d55e00, \
Reddish Purple=cc79a7",
    ),
    ("Accessible: Tol bright", "Blue=4477aa, Cyan=66ccee, Green=228833, Yellow=ccbb44, Red=ee6677, Purple=aa3377, Grey=bbbbbb"),
    ("Accessible: Tol vibrant", "Orange=ee7733, Blue=0077bb, Cyan=33bbee, Magenta=ee3377, Red=cc3311, Teal=009988, Grey=bbbbbb"),
    (
        "Accessible: Tol muted",
        "Rose=cc6677, Indigo=332288, Sand=ddcc77, Green=117733, Cyan=88ccee, Wine=882255, Teal=44aa99, Olive=999933, \
Purple=aa4499, Pale Grey=dddddd",
    ),
    (
        "Accessible: contrast 4.5 on white",
        "Red=c81e1e, Orange=b43403, Amber=8e4b10, Green=046c4e, Teal=036672, Blue=1a56db, Indigo=5145cd, \
Purple=7e3af2, Pink=bf125d, Gray=4b5563",
    ),
];

fn parse_hex(s: &str) -> [u8; 3] {
    let v = u32::from_str_radix(s, 16).unwrap_or(0);
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

fn swatch_groups() -> Vec<Group<Swatch>> {
    let group = |name: &str, items: Vec<Swatch>| Group { name: name.to_string(), items };
    // Older commands use the index of these colors, so they stay at the start.
    let basics = crate::formats_pro::default_swatches().into_iter().map(|(n, c)| Swatch::new(n, SwatchColor::from_rgb8([c.r, c.g, c.b])));
    let mut out = vec![group("Basics", basics.collect())];
    let ink = |name: String, c: [f32; 4]| Swatch { name, color: SwatchColor::Cmyk(c), kind: SwatchKind::Normal };
    let mut print: Vec<Swatch> = [
        ("Cyan", [1.0, 0.0, 0.0, 0.0]),
        ("Magenta", [0.0, 1.0, 0.0, 0.0]),
        ("Yellow", [0.0, 0.0, 1.0, 0.0]),
        ("Black", [0.0, 0.0, 0.0, 1.0]),
        ("Red (M+Y)", [0.0, 1.0, 1.0, 0.0]),
        ("Green (C+Y)", [1.0, 0.0, 1.0, 0.0]),
        ("Blue (C+M)", [1.0, 1.0, 0.0, 0.0]),
        ("Rich Black", [0.6, 0.4, 0.4, 1.0]),
    ]
    .into_iter()
    .map(|(n, c)| ink(n.to_string(), c))
    .collect();
    for (i, name) in ["Cyan", "Magenta", "Yellow", "Black"].iter().enumerate() {
        for tint in [75, 50, 25, 10] {
            let mut c = [0.0; 4];
            c[i] = tint as f32 / 100.0;
            print.push(ink(format!("{name} {tint}%"), c));
        }
    }
    out.push(group("Print (CMYK)", print));
    out.push(group("Grays", (0..=20).map(|i| Swatch::new(format!("Gray {}%", 100 - i * 5), SwatchColor::Gray(i as f32 / 20.0))).collect()));
    let words: Vec<&str> = WEB.split_whitespace().collect();
    out.push(group("Web", words.chunks_exact(2).map(|w| Swatch::new(w[0], SwatchColor::from_rgb8(parse_hex(w[1])))).collect()));
    for (name, list) in NAMED {
        let items = list.split(',').filter_map(|e| e.trim().split_once('=')).map(|(n, c)| Swatch::new(n, SwatchColor::from_rgb8(parse_hex(c))));
        out.push(group(name, items.collect()));
    }
    out
}

// ---- Built-in gradients ------------------------------------------------------------------

/// Groups of gradients as `name=hex hex ...`.
const GRADIENTS: &[(&str, &str)] = &[
    (
        "Sky",
        "Sunrise=2b1055 7597de fbc2a0 ffecd2, Clear Noon=1c6dd0 6fb7f2 d8f0ff, Golden Hour=3b1f4a a8455a f28f5b ffd98a, Blue Hour=0b1530 1f3b73 5b7fb8 c7a9c9, \
Storm=1d242d 47535f 8a97a3 c4ccd3, Night=02030a 0a1130 1f2a5c, Polar Light=04121f 0b5a56 3fd08a b7f7c4, Overcast=8f9ba6 bcc6cd e4e9ec",
    ),
    (
        "Warm",
        "Ember=1a0503 7a1207 e0480d ffc15a, Lava=130000 8c0000 ff3c00 ffd200, Peach Cream=ff9a8b ff6a88 ff99ac, Terracotta=5a2415 b5533c e6a57e, \
Honey=7a4100 d98e04 ffe28a, Autumn=4a1d0f 9b3d12 d98324 f2cf66, Rose=5b0e2d c2385f f7a8b8, Apricot=f6a96c fbd1a2 fff1df",
    ),
    (
        "Cool",
        "Deep Sea=001219 005f73 0a9396 94d2bd, Glacier=0f3b5f 4f9fc6 c9ecf7 ffffff, Mint=0b6e4f 48c9a0 d5f7e8, Violet Ice=2d1e6b 6f63d9 c5c6ff, \
Steel Blue=16222f 3f5d78 9fb7cc, Lagoon=023e58 0ead9f 9ff3d5, Midnight=0a0a23 28286b 5c5cb8, Frost=dfeaf3 f4f9fc ffffff",
    ),
    (
        "Nature",
        "Forest=0b1f10 1f5130 5d9a57 cbe5a0, Meadow=2f6b1f 8fc13e f3f1a2, Desert=6b3f1f c98d4b f3dbab, Moss=1c2411 55652c a7b86a, \
Coral Reef=023047 219ebc ffb4a2 ff6f61, Lavender Field=2f1b4e 7a56b0 cdb4ee, Clay=3d231a 8c5a43 d7b49a, Savanna=3a2a0c 9c7a21 e9cf73",
    ),
    (
        "Metal",
        "Gold=6b4a0f d4af37 fff3b8 b8860b 7a5512, Silver=6f767c d9dee2 ffffff a9b1b8 7c848b, Copper=4f2412 b87333 ffd3b0 9a5427 5e2c15, \
Rose Gold=7d4a41 dba798 ffe7df c08474 8a5248, Chrome=20262c 9fb0bf ffffff 45525e c9d6e0, Brass=544610 b5a042 f7efb0 948023 5c4d13, \
Gunmetal=15191d 4c555d 8d98a2 353c43",
    ),
    (
        "Pastel",
        "Cotton Candy=fbc2eb a6c1ee, Sherbet=ffd3a5 fd9ec0, Soft Mint=d4fc79 c1f0dc, Baby Blue=e0f3ff c5d6f7, Lilac=e8d5f9 fbd9ec, \
Vanilla=fff6e0 fbe0c3, Unicorn=fbd5d9 fdf0b5 c3edd0 c2e2fa d9caf7",
    ),
    (
        "Neon",
        "Cyber=0d0221 b1006e ff2ec4 00f0ff, Laser=ff0080 7928ca 00d4ff, Acid=0a0f00 9dff00 f4ff8a, Synthwave=1a0638 7b1fa2 ff4f9a ffb84d, \
Ultraviolet=12002f 5b00ff e14dff, Electric=000428 004e92 00e5ff",
    ),
    (
        "Tone maps",
        "Sepia=1c0f07 6e4a2c c9a77a fbf0dc, Cyanotype=0a1a2f 1d4e89 a9c9e8 f7fbff, Selenium=120d14 5a4c5f b9aebb faf7fa, \
Teal and Orange=04242c 1c6470 d98c5f ffe2c2, Bleach=101214 5e6468 b9bcb8 fbfaf4, Red and Blue=0b1a5e 8c1f5a ff5a45 ffe9d6",
    ),
    (
        "Data",
        "Viridis=440154 482878 3e4989 31688e 26828e 1f9e89 35b779 6ece58 b5de2b fde725, \
Magma=000004 180f3d 440f76 721f81 9e2f7f cd4071 f1605d fd9668 feca8d fcfdbf, Inferno=000004 1b0c41 4a0c6b 781c6d a52c60 cf4446 ed6925 fb9b06 f7d13d fcffa4, \
Plasma=0d0887 46039f 7201a8 9c179e bd3786 d8576b ed7953 fb9f3a fdca26 f0f921, Cividis=00224e 123570 3b496c 575d6d 707173 8a8678 a59c74 c3b369 e1cc55 fee838, \
Blue-White-Red=2166ac 92c5de f7f7f7 f4a582 b2182b, Purple-White-Green=762a83 c2a5cf f7f7f7 a6dba0 1b7837, Spectrum=ff0000 ffff00 00ff00 00ffff 0000ff ff00ff ff0000",
    ),
];

fn gradient_groups() -> Vec<Group<Gradient>> {
    // Older commands use the index of these gradients, so they stay at the start.
    let basics = crate::formats_pro::default_gradients().iter().map(Gradient::from_preset).collect();
    let mut out = vec![Group { name: "Basics".to_string(), items: basics }];
    let stop = |pos: f32, value: StopColor| Stop { pos, mid: 0.5, value };
    let clear = |a: f32, b: f32| vec![Stop { pos: 0.0, mid: 0.5, value: a }, Stop { pos: 1.0, mid: 0.5, value: b }];
    let solid = |name: &str, a: StopColor, b: StopColor, opacity| Gradient {
        name: name.to_string(),
        kind: GradientKind::Solid { smoothness: 1.0, colors: vec![stop(0.0, a), stop(1.0, b)], opacity },
    };
    let fixed = |c: [u8; 3]| StopColor::Fixed(SwatchColor::from_rgb8(c));
    out.push(Group {
        name: "Tool colors".to_string(),
        items: vec![
            solid("Foreground to Background", StopColor::Foreground, StopColor::Background, clear(1.0, 1.0)),
            solid("Foreground to Transparent", StopColor::Foreground, StopColor::Foreground, clear(1.0, 0.0)),
            solid("Background to Transparent", StopColor::Background, StopColor::Background, clear(1.0, 0.0)),
            solid("Black to Transparent", fixed([0; 3]), fixed([0; 3]), clear(1.0, 0.0)),
            solid("White to Transparent", fixed([255; 3]), fixed([255; 3]), clear(1.0, 0.0)),
        ],
    });
    for (name, list) in GRADIENTS {
        let items = list.split(',').filter_map(|e| e.trim().split_once('=')).map(|(n, colors)| {
            let colors: Vec<[u8; 3]> = colors.split_whitespace().map(parse_hex).collect();
            Gradient::even(n, &colors)
        });
        out.push(Group { name: name.to_string(), items: items.collect() });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_library_has_enough_presets_and_keeps_the_old_index_values() {
        let l = Library::built_in();
        assert!(
            l.swatches.len() >= 200 && l.gradients.len() >= 60 && l.patterns.len() >= 40,
            "{} {} {}",
            l.swatches.len(),
            l.gradients.len(),
            l.patterns.len()
        );
        let web = &l.swatches.groups[l.swatches.group_index("Web").unwrap()];
        assert_eq!(web.items.len(), 141);
        for (i, (name, c)) in crate::formats_pro::default_swatches().iter().enumerate() {
            let s = l.swatches.get(i).unwrap();
            assert_eq!((&s.name, s.color.to_rgb8()), (name, [c.r, c.g, c.b]));
        }
        for (i, g) in crate::formats_pro::default_gradients().iter().enumerate() {
            assert_eq!(l.gradients.get(i).unwrap().name, g.name);
        }
        for (i, p) in crate::formats_pro::default_patterns().iter().enumerate() {
            assert_eq!(&l.patterns.get(i).unwrap().to_preset(), p);
        }
        for shelf in [l.swatches.groups.iter().map(|g| &g.name).collect::<Vec<_>>(), l.gradients.groups.iter().map(|g| &g.name).collect()] {
            let unique: std::collections::HashSet<_> = shelf.iter().collect();
            assert_eq!(unique.len(), shelf.len());
        }
        for i in 0..l.gradients.len() {
            assert_eq!(l.gradient_thumbnail(i, 32, 4, &ToolColors::default()).unwrap().data.len(), 32 * 4 * 4);
        }
    }

    #[test]
    fn contrast_colors_reach_the_limit_of_the_accessibility_rules() {
        let l = Library::built_in();
        let g = l.swatches.groups.iter().find(|g| g.name.contains("contrast 4.5")).unwrap();
        for s in &g.items {
            let [r, g, b] = s.color.to_rgb8().map(|v| super::super::colors::decode_srgb(v as f64 / 255.0));
            let contrast = 1.05 / (0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05);
            assert!(contrast >= 4.5, "{} {contrast}", s.name);
        }
    }

    #[test]
    fn items_move_between_groups() {
        let s = |n: &str| Swatch::new(n, SwatchColor::Gray(0.5));
        let mut shelf =
            Shelf { groups: vec![Group { name: "A".into(), items: vec![s("1"), s("2")] }, Group { name: "B".into(), items: vec![s("3")] }] };
        let names = |x: &Shelf<Swatch>| x.groups.iter().map(|g| g.items.iter().map(|i| i.name.clone()).collect::<String>()).collect::<Vec<_>>();
        shelf.relocate(0, Some("B"), 5).unwrap();
        assert_eq!(names(&shelf), ["2", "31"]);
        shelf.relocate(2, None, 0).unwrap();
        assert_eq!(names(&shelf), ["12", "3"]);
        assert!(shelf.relocate(9, None, 0).is_err() && shelf.relocate(0, Some("C"), 0).is_err());
        assert_eq!(shelf.remove(2).unwrap().name, "3");
        assert!(shelf.remove(2).is_none());
        shelf.add("C", vec![s("4")]).unwrap();
        assert_eq!(names(&shelf), ["12", "", "4"]);
    }
}
