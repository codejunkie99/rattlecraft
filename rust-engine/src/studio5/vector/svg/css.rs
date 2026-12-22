//! Values and style rules of SVG: numbers, lengths, colors, transforms and CSS selectors.

use std::collections::HashMap;

use super::xml::Node;
use crate::studio5::vector::geom::Matrix;

/// All numbers of a list. The list ends at the first text that is not a number. A sign also
/// starts a new number, as in `10-5`.
pub fn numbers(text: &str) -> Vec<f64> {
    let mut spaced = String::with_capacity(text.len() + 8);
    let mut last = ' ';
    for c in text.chars() {
        if matches!(c, '-' | '+') && (last.is_ascii_digit() || last == '.') {
            spaced.push(' ');
        }
        spaced.push(c);
        last = c;
    }
    spaced.split([' ', ',', '\t', '\n', '\r']).filter(|t| !t.is_empty()).map_while(|t| t.parse::<f64>().ok().filter(|v| v.is_finite())).collect()
}

/// A length in pixels. `percent` is the size for 100 %.
pub fn length(text: &str, percent: f64, font_size: f64) -> Option<f64> {
    let t = text.trim();
    // `e` can start an exponent or the unit `em`.
    let cut = t.char_indices().find(|&(i, c)| {
        let next = t[i + c.len_utf8()..].chars().next();
        !(c.is_ascii_digit()
            || matches!(c, '.' | '+' | '-')
            || (matches!(c, 'e' | 'E') && next.is_some_and(|n| n.is_ascii_digit() || n == '-' || n == '+')))
    });
    let (number, unit) = t.split_at(cut.map_or(t.len(), |c| c.0));
    let scale = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "px" => 1.0,
        "pt" => 4.0 / 3.0,
        "pc" => 16.0,
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        "q" => 96.0 / 101.6,
        "em" => font_size,
        "ex" | "ch" => font_size * 0.5,
        "rem" => 16.0,
        "%" => percent / 100.0,
        _ => return None,
    };
    number.parse::<f64>().ok().map(|v| v * scale).filter(|v| v.is_finite())
}

pub fn transform(text: &str) -> Option<Matrix> {
    let mut m = Matrix::IDENTITY;
    let mut rest = text.trim();
    while !rest.is_empty() && rest != "none" {
        let (name, after) = rest.split_once('(')?;
        let (args, after) = after.split_once(')')?;
        let v: Vec<f64> = args
            .split([' ', ',', '\t', '\n', '\r'])
            .filter(|t| !t.is_empty())
            .map(|t| t.trim_end_matches("px").trim_end_matches("deg").parse::<f64>().ok())
            .collect::<Option<_>>()?;
        let next = match (name.trim(), &v[..]) {
            ("matrix", &[a, b, c, d, e, f]) => Matrix::new(a, b, c, d, e, f),
            ("translate", &[x]) => Matrix::translate(x, 0.0),
            ("translate", &[x, y]) => Matrix::translate(x, y),
            ("scale", &[s]) => Matrix::scale(s, s),
            ("scale", &[x, y]) => Matrix::scale(x, y),
            ("rotate", &[a]) => turn(a),
            ("rotate", &[a, x, y]) => Matrix::translate(-x, -y).then(turn(a)).then(Matrix::translate(x, y)),
            ("skewX", &[a]) => Matrix::new(1.0, 0.0, a.to_radians().tan(), 1.0, 0.0, 0.0),
            ("skewY", &[a]) => Matrix::new(1.0, a.to_radians().tan(), 0.0, 1.0, 0.0, 0.0),
            _ => return None,
        };
        m = next.then(m);
        rest = after.trim_start_matches(|c: char| c == ',' || c.is_whitespace());
    }
    m.is_finite().then_some(m)
}

fn turn(degrees: f64) -> Matrix {
    let (s, c) = degrees.to_radians().sin_cos();
    Matrix::new(c, s, -s, c, 0.0, 0.0)
}

/// Named colors, `#` colors, `rgb()`, `rgba()`, `hsl()` and `hsla()`.
pub fn parse_color(text: &str, current: [u8; 4]) -> Option<[u8; 4]> {
    let t = text.trim().to_ascii_lowercase();
    if t == "currentcolor" {
        return Some(current);
    }
    if t == "transparent" {
        return Some([0; 4]);
    }
    if let Some(h) = t.strip_prefix('#') {
        let d: Vec<u8> = h.chars().map(|c| c.to_digit(16).map(|v| v as u8)).collect::<Option<_>>()?;
        return match d.len() {
            3 | 4 => Some([d[0] * 17, d[1] * 17, d[2] * 17, d.get(3).map_or(255, |a| a * 17)]),
            6 | 8 => Some([d[0] * 16 + d[1], d[2] * 16 + d[3], d[4] * 16 + d[5], if d.len() == 8 { d[6] * 16 + d[7] } else { 255 }]),
            _ => None,
        };
    }
    if let Some((name, args)) = t.split_once('(') {
        let v: Vec<&str> = args.trim_end().strip_suffix(')')?.split([',', ' ', '/']).filter(|p| !p.is_empty()).collect();
        if v.len() < 3 {
            return None;
        }
        let number = |s: &str, percent: f64| -> Option<f64> {
            let n = match s.strip_suffix('%') {
                Some(p) => p.parse::<f64>().ok()? * percent / 100.0,
                None => s.trim_end_matches("deg").parse::<f64>().ok()?,
            };
            n.is_finite().then_some(n)
        };
        let alpha = v.get(3).map_or(Some(1.0), |a| number(a, 1.0))?;
        let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        return match name.trim() {
            "rgb" | "rgba" => {
                let c = |i: usize| number(v[i], 255.0).map(|n| n.round().clamp(0.0, 255.0) as u8);
                Some([c(0)?, c(1)?, c(2)?, a])
            }
            "hsl" | "hsla" => {
                let (h, s, l) =
                    (number(v[0], 360.0)?.rem_euclid(360.0) / 30.0, number(v[1], 1.0)?.clamp(0.0, 1.0), number(v[2], 1.0)?.clamp(0.0, 1.0));
                let f = |n: f64| {
                    let k = (n + h) % 12.0;
                    ((l - s * l.min(1.0 - l) * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)) * 255.0).round() as u8
                };
                Some([f(0.0), f(8.0), f(4.0), a])
            }
            _ => None,
        };
    }
    let hex = NAMES.split_ascii_whitespace().find_map(|n| n.split_once(':').filter(|n| n.0 == t))?.1;
    let v = u32::from_str_radix(hex, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8, 255])
}

const NAMES: &str = "aliceblue:f0f8ff antiquewhite:faebd7 aqua:00ffff aquamarine:7fffd4 azure:f0ffff beige:f5f5dc bisque:ffe4c4 black:000000 blanchedalmond:ffebcd blue:0000ff blueviolet:8a2be2 brown:a52a2a burlywood:deb887 cadetblue:5f9ea0 chartreuse:7fff00 chocolate:d2691e coral:ff7f50 cornflowerblue:6495ed cornsilk:fff8dc crimson:dc143c cyan:00ffff darkblue:00008b darkcyan:008b8b darkgoldenrod:b8860b darkgray:a9a9a9 darkgreen:006400 darkgrey:a9a9a9 darkkhaki:bdb76b darkmagenta:8b008b darkolivegreen:556b2f darkorange:ff8c00 darkorchid:9932cc darkred:8b0000 darksalmon:e9967a darkseagreen:8fbc8f darkslateblue:483d8b darkslategray:2f4f4f darkslategrey:2f4f4f darkturquoise:00ced1 darkviolet:9400d3 deeppink:ff1493 deepskyblue:00bfff dimgray:696969 dimgrey:696969 dodgerblue:1e90ff firebrick:b22222 floralwhite:fffaf0 forestgreen:228b22 fuchsia:ff00ff gainsboro:dcdcdc ghostwhite:f8f8ff gold:ffd700 goldenrod:daa520 gray:808080 green:008000 greenyellow:adff2f grey:808080 honeydew:f0fff0 hotpink:ff69b4 indianred:cd5c5c indigo:4b0082 ivory:fffff0 khaki:f0e68c lavender:e6e6fa lavenderblush:fff0f5 lawngreen:7cfc00 lemonchiffon:fffacd lightblue:add8e6 lightcoral:f08080 lightcyan:e0ffff lightgoldenrodyellow:fafad2 lightgray:d3d3d3 lightgreen:90ee90 lightgrey:d3d3d3 lightpink:ffb6c1 lightsalmon:ffa07a lightseagreen:20b2aa lightskyblue:87cefa lightslategray:778899 lightslategrey:778899 lightsteelblue:b0c4de lightyellow:ffffe0 lime:00ff00 limegreen:32cd32 linen:faf0e6 magenta:ff00ff maroon:800000 mediumaquamarine:66cdaa mediumblue:0000cd mediumorchid:ba55d3 mediumpurple:9370db mediumseagreen:3cb371 mediumslateblue:7b68ee mediumspringgreen:00fa9a mediumturquoise:48d1cc mediumvioletred:c71585 midnightblue:191970 mintcream:f5fffa mistyrose:ffe4e1 moccasin:ffe4b5 navajowhite:ffdead navy:000080 oldlace:fdf5e6 olive:808000 olivedrab:6b8e23 orange:ffa500 orangered:ff4500 orchid:da70d6 palegoldenrod:eee8aa palegreen:98fb98 paleturquoise:afeeee palevioletred:db7093 papayawhip:ffefd5 peachpuff:ffdab9 peru:cd853f pink:ffc0cb plum:dda0dd powderblue:b0e0e6 purple:800080 rebeccapurple:663399 red:ff0000 rosybrown:bc8f8f royalblue:4169e1 saddlebrown:8b4513 salmon:fa8072 sandybrown:f4a460 seagreen:2e8b57 seashell:fff5ee sienna:a0522d silver:c0c0c0 skyblue:87ceeb slateblue:6a5acd slategray:708090 slategrey:708090 snow:fffafa springgreen:00ff7f steelblue:4682b4 tan:d2b48c teal:008080 thistle:d8bfd8 tomato:ff6347 turquoise:40e0d0 violet:ee82ee wheat:f5deb3 white:ffffff whitesmoke:f5f5f5 yellow:ffff00 yellowgreen:9acd32";

/// The parts of a simple selector, for example `rect.big#one`.
#[derive(Default)]
struct Selector {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
}

#[derive(Default)]
pub struct Rules {
    list: Vec<(Selector, Vec<(String, String)>)>,
}

fn declarations(text: &str) -> Vec<(String, String)> {
    text.split(';')
        .filter_map(|d| d.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().trim_end_matches("!important").trim().to_string()))
        .filter(|(k, v)| !k.is_empty() && !v.is_empty())
        .collect()
}

impl Rules {
    pub fn add(&mut self, css: &str, warnings: &mut Vec<String>) {
        let mut text = String::new();
        let mut rest = css;
        while let Some((a, b)) = rest.split_once("/*") {
            text.push_str(a);
            rest = b.split_once("*/").map_or("", |s| s.1);
        }
        text.push_str(rest);
        let mut rest = text.as_str();
        while let Some((names, after)) = rest.split_once('{') {
            if names.trim_start().starts_with('@') {
                // Skips the complete block, which can contain other blocks.
                let mut depth = 1;
                let end = after.char_indices().find(|(_, c)| {
                    depth += match c {
                        '{' => 1,
                        '}' => -1,
                        _ => 0,
                    };
                    depth == 0
                });
                rest = end.map_or("", |(i, _)| &after[i + 1..]);
                warnings.push("A style block that starts with `@` is ignored".into());
                continue;
            }
            let (body, next) = after.split_once('}').unwrap_or((after, ""));
            for name in names.split(',') {
                match selector(name.trim()) {
                    Some(s) if self.list.len() < 20_000 => self.list.push((s, declarations(body))),
                    _ => warnings.push(format!("The style selector `{}` is ignored", name.trim().chars().take(60).collect::<String>())),
                }
            }
            rest = next;
        }
        // The order of the file decides between rules with the same weight.
        self.list.sort_by_key(|(s, _)| (s.id.is_some(), s.classes.len(), s.tag.is_some()));
    }

    /// The properties of an element: attributes, then rules, then the `style` attribute.
    pub fn of(&self, n: &Node) -> HashMap<String, String> {
        let mut out: HashMap<String, String> = n.attrs.iter().filter(|a| a.0 != "style" && a.0 != "class").cloned().collect();
        let classes: Vec<&str> = n.attr("class").map(|c| c.split_whitespace().collect()).unwrap_or_default();
        for (s, d) in &self.list {
            let fits = s.tag.as_ref().is_none_or(|t| *t == n.name)
                && s.id.as_ref().is_none_or(|i| n.attr("id") == Some(i.as_str()))
                && s.classes.iter().all(|c| classes.contains(&c.as_str()));
            if fits {
                out.extend(d.iter().cloned());
            }
        }
        out.extend(n.attr("style").map(declarations).unwrap_or_default());
        out
    }
}

fn selector(text: &str) -> Option<Selector> {
    if text.is_empty() || text.contains(|c: char| c.is_whitespace() || ">+~:[]".contains(c)) {
        return None;
    }
    let mut s = Selector::default();
    let mut rest = text;
    while !rest.is_empty() {
        let kind = rest.chars().next()?;
        let body = if kind == '.' || kind == '#' { &rest[1..] } else { rest };
        let end = body.find(['.', '#']).unwrap_or(body.len());
        let (name, next) = body.split_at(end);
        if name.is_empty() {
            return None;
        }
        match kind {
            '.' => s.classes.push(name.into()),
            '#' => s.id = Some(name.into()),
            _ if name == "*" => {}
            _ => s.tag = Some(name.into()),
        }
        rest = next;
    }
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        let c = |t| parse_color(t, [1, 2, 3, 4]);
        assert_eq!(c("#1af"), Some([0x11, 0xaa, 0xff, 255]));
        assert_eq!(c("#10203040"), Some([16, 32, 48, 64]));
        assert_eq!(c("rgb(10, 20%, 300)"), Some([10, 51, 255, 255]));
        assert_eq!(c("rgb(10 20 30 / 50%)"), Some([10, 20, 30, 128]));
        assert_eq!(c("hsl(120, 100%, 25%)"), Some([0, 128, 0, 255]));
        assert_eq!(c("RebeccaPurple"), Some([0x66, 0x33, 0x99, 255]));
        assert_eq!(c("currentColor"), Some([1, 2, 3, 4]));
        assert_eq!(NAMES.split_ascii_whitespace().count(), 148);
        for bad in ["", "#12", "#é", "rgb(1,2)", "rgb(a,b,c)", "nocolor", "rgb(", "hsl(1,2,3"] {
            assert_eq!(c(bad), None, "{bad}");
        }
    }

    #[test]
    fn lengths_and_transforms() {
        assert_eq!(length("1in", 0.0, 16.0), Some(96.0));
        assert_eq!(length("50%", 200.0, 16.0), Some(100.0));
        assert_eq!(length("2em", 0.0, 10.0), Some(20.0));
        assert_eq!(length("1e2px", 0.0, 10.0), Some(100.0));
        assert_eq!(length("é", 0.0, 10.0), None);
        assert_eq!(numbers("1,2 3-4.5\n1e-2"), [1.0, 2.0, 3.0, -4.5, 0.01]);
        // The last function acts first.
        let m = transform("translate(10,20) scale(2)").unwrap();
        let p = m.apply(crate::studio5::vector::geom::pt(3.0, 4.0));
        assert!((p.x - 16.0).abs() < 1e-12 && (p.y - 28.0).abs() < 1e-12);
        let p = transform("rotate(90 10 10)").unwrap().apply(crate::studio5::vector::geom::pt(20.0, 10.0));
        assert!((p.x - 10.0).abs() < 1e-9 && (p.y - 20.0).abs() < 1e-9);
        assert!(transform("rotate(").is_none() && transform("spin(3)").is_none());
    }

    #[test]
    fn rule_order() {
        let mut r = Rules::default();
        let mut w = Vec::new();
        r.add(
            "#a{fill:red} .b{fill:blue;stroke:green} rect{fill:lime} /* x */ g > rect{fill:black} @media print{rect{fill:gray}} rect.b{stroke:pink}",
            &mut w,
        );
        let node = Node {
            name: "rect".into(),
            attrs: [("id", "a"), ("class", "b c"), ("fill", "white"), ("x", "1")].map(|(a, b)| (a.into(), b.into())).to_vec(),
            ..Default::default()
        };
        let p = r.of(&node);
        assert_eq!((p["fill"].as_str(), p["stroke"].as_str(), p["x"].as_str()), ("red", "pink", "1"));
        assert_eq!(w.len(), 2);
    }
}
