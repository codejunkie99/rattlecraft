//! Motion of the interface.
//!
//! A movement tells where a surface comes from. It starts fast and is short, so that nobody waits for it.
//! Rune obeys the "reduce motion" setting of the system: it then leaves out scale and movement and keeps a short fade.

use rune::{Curve, Easing, El, Transition};

/// A strong ease-out. Most of the distance is done in the first third of the time.
const OUT: Easing = Easing::cubic(0.23, 1.0, 0.32, 1.0);
const OPEN: Curve = Curve::tween(0.18, OUT);
/// The user already decided to close the surface, so this is faster than the opening.
const CLOSE: Curve = Curve::tween(0.12, OUT);

/// A button becomes a little smaller while the pointer holds it. The hover color fades in and out.
pub fn button(e: El) -> El {
    e.press_scale(0.97).hover_motion(Curve::tween(0.1, OUT), Curve::tween(0.16, OUT))
}

/// A dialog or a popover appears from 97 % of its size.
pub fn surface(e: El) -> El {
    e.transition(Transition::scale(0.97)).transition_motion(OPEN, CLOSE)
}

/// The layer behind a surface. The standard fade is slower than the surface and would hold it back.
pub fn layer(e: El) -> El {
    e.transition(Transition::opacity()).transition_motion(OPEN, CLOSE)
}

/// A message moves in from below.
pub fn toast(e: El) -> El {
    e.transition(Transition::offset(0.0, 16.0).combined(Transition::opacity())).transition_motion(OPEN, CLOSE)
}

/// A surface that a person opens with the keyboard many times in an hour appears at once.
pub fn still(e: El) -> El {
    e.transition(Transition::none())
}

/// A part of a panel that opens below its title.
pub fn fold(e: El, open: bool) -> El {
    e.animated_height_auto(open, OPEN)
}
