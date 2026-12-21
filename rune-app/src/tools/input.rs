//! Pen data of a drag, and names of keys.
//!
//! The proven events of the framework have no pen data and only a few key names. If a type of the framework implements
//! `Debug`, its debug text shows all fields and names. [`debug_text!`] reads this text and gives `None` for a type
//! without `Debug`, so the code compiles in both cases. This path is not tested with a real pen.

use rune::Drag;

/// The state of the pen at one event. `None` means that the device or the framework gives no value.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pen {
    /// 0 to 1.
    pub pressure: Option<f32>,
    /// Degrees from the vertical to the right and to the person, -90 to 90.
    pub tilt: Option<[f32; 2]>,
    /// Rotation of the barrel in degrees.
    pub twist: Option<f32>,
    /// The wheel of the barrel, -1 to 1.
    pub wheel: Option<f32>,
}

/// Two traits with the same method name. The compiler finds the method for `Probe<T>` first. If `T` does not implement
/// `Debug`, only the method for `&Probe<T>` is left.
pub mod probe {
    use std::fmt::Debug;

    pub struct Probe<'a, T>(pub &'a T);

    pub trait WithDebug {
        fn debug_text(&self) -> Option<String>;
    }

    pub trait WithoutDebug {
        fn debug_text(&self) -> Option<String>;
    }

    impl<T: Debug> WithDebug for Probe<'_, T> {
        fn debug_text(&self) -> Option<String> {
            Some(format!("{:?}", self.0))
        }
    }

    impl<T> WithoutDebug for &Probe<'_, T> {
        fn debug_text(&self) -> Option<String> {
            None
        }
    }
}

/// The debug text of a reference, or `None` if its type does not implement `Debug`.
macro_rules! debug_text {
    ($v:expr) => {{
        #[allow(unused_imports)]
        use $crate::tools::input::probe::{Probe, WithDebug, WithoutDebug};
        (&Probe($v)).debug_text()
    }};
}
pub(crate) use debug_text;

pub fn pen_of(d: &Drag) -> Pen {
    debug_text!(d).map_or(Pen::default(), |t| parse(&t))
}

/// The number after `name:` in a debug text, also inside `Some(…)`.
fn number(text: &str, names: &[&str]) -> Option<f32> {
    names.iter().find_map(|name| {
        let at = text.match_indices(name).map(|(i, _)| i).find(|i| {
            let whole_word = !text[..*i].ends_with(|c: char| c.is_alphanumeric() || c == '_');
            whole_word && text[i + name.len()..].starts_with(':')
        })?;
        let v = text[at + name.len() + 1..].trim_start();
        let v = v.strip_prefix("Some(").unwrap_or(v).trim_start();
        let end = v.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e'))).unwrap_or(v.len());
        v[..end].parse().ok()
    })
}

fn parse(text: &str) -> Pen {
    let tilt = number(text, &["tilt_x", "x_tilt"]).zip(number(text, &["tilt_y", "y_tilt"]));
    Pen {
        pressure: number(text, &["pressure", "force"]).filter(|p| (0.0..=1.0).contains(p)),
        tilt: tilt.map(|(x, y)| [x.clamp(-90.0, 90.0), y.clamp(-90.0, 90.0)]),
        twist: number(text, &["twist"]),
        wheel: number(text, &["tangential_pressure"]).map(|v| v.clamp(-1.0, 1.0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_debug_text_shows_the_pen_data() {
        let p = parse("Drag { x: 1.0, y: 2.0, phase: Move, pressure: Some(0.25), tilt_x: -30.0, tilt_y: 12.5, twist: 90 }");
        assert_eq!(p, Pen { pressure: Some(0.25), tilt: Some([-30.0, 12.5]), twist: Some(90.0), wheel: None });
        assert_eq!(parse("Drag { x: 1.0, y: 2.0, dx: 0.0, pressure: None }"), Pen::default());
        assert_eq!(parse("Drag { max_pressure: 5.0 }").pressure, None);
    }

    #[test]
    fn a_type_without_debug_gives_no_text() {
        struct Silent;
        #[derive(Debug)]
        struct Loud;
        assert_eq!(debug_text!(&Silent), None);
        assert_eq!(debug_text!(&Loud), Some("Loud".to_string()));
    }
}
