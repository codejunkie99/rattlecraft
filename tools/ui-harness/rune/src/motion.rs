//! Motion types. The harness draws only the final state, so it accepts these values and drops them.
//!
//! The signatures come from the real source: see "Functions from the real source" in `API.md`.

/// The speed of a movement over its time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Easing(());

impl Easing {
    /// The same four numbers as `cubic-bezier()` in CSS.
    pub const fn cubic(_x1: f32, _y1: f32, _x2: f32, _y2: f32) -> Self {
        Self(())
    }
}

/// A movement with a duration in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Curve(());

impl Curve {
    pub const fn tween(_duration: f32, _easing: Easing) -> Self {
        Self(())
    }
}

/// What the functions of [`El`](crate::El) take. Each [`Curve`] can become one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anim(());

impl From<Curve> for Anim {
    fn from(_: Curve) -> Self {
        Self(())
    }
}

/// How an element appears and disappears.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transition(());

impl Transition {
    pub fn none() -> Self {
        Self(())
    }

    pub fn opacity() -> Self {
        Self(())
    }

    /// From and to a different size, with a fade.
    pub fn scale(_scale: f32) -> Self {
        Self(())
    }

    /// From and to a different place.
    pub fn offset(_x: f32, _y: f32) -> Self {
        Self(())
    }

    pub fn combined(self, _other: Self) -> Self {
        self
    }
}

/// The text of a program for the GPU.
#[derive(Clone, Debug)]
pub struct ShaderSpec(());

impl From<&str> for ShaderSpec {
    fn from(_: &str) -> Self {
        Self(())
    }
}

/// A program for the GPU that changes the pixels of an element. The harness draws the element without it. The real
/// framework does the same where no shader can run.
#[derive(Clone, Debug)]
pub struct ElementShader(());

impl ElementShader {
    pub fn new(_spec: impl Into<ShaderSpec>) -> Self {
        Self(())
    }

    /// True lets the program see the time, so the window draws in each frame.
    pub fn clock(self, _enabled: bool) -> Self {
        self
    }
}
