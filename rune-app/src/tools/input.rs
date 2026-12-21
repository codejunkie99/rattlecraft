//! Pen data of a drag, and names of keys.

use rune::{Drag, Key, Mods};

/// The state of the pen at one event. `None` means that the device gives no value.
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
    /// The person uses the eraser end of the pen.
    pub eraser: bool,
    /// The modifier keys that were down at the start of the drag. A mouse has them too.
    pub mods: Mods,
}

/// The pen data of an event. A mouse has only the modifier keys.
pub fn pen_of(d: &Drag) -> Pen {
    let mods = d.press_mods();
    d.metrics().map_or(Pen { mods, ..Pen::default() }, |m| Pen {
        pressure: m.pressure,
        tilt: Some([m.tilt_x, m.tilt_y]),
        twist: Some(m.twist),
        wheel: m.tangential_pressure,
        eraser: m.eraser,
        mods,
    })
}

/// The name of a key in lower case, for example "left" or "f5". A key that the application does not use has no name.
pub fn key_name(key: &Key) -> Option<String> {
    Some(
        match key {
            Key::Text(t) => return Some(t.to_lowercase()),
            Key::Command(c) => return Some(c.to_lowercase().collect()),
            Key::Function(n) => return Some(format!("f{n}")),
            Key::Escape => "escape",
            Key::Enter => "enter",
            Key::Tab => "tab",
            Key::Backspace => "backspace",
            Key::Delete => "delete",
            Key::Insert => "insert",
            Key::Left => "left",
            Key::Right => "right",
            Key::Up => "up",
            Key::Down => "down",
            Key::Home => "home",
            Key::End => "end",
            Key::PageUp => "pageup",
            Key::PageDown => "pagedown",
            _ => return None,
        }
        .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_have_the_names_of_the_shortcuts() {
        assert_eq!(key_name(&Key::Function(5)).as_deref(), Some("f5"));
        assert_eq!(key_name(&Key::Text("Q".into())).as_deref(), Some("q"));
        assert_eq!(key_name(&Key::Delete).as_deref(), Some("delete"));
    }
}
