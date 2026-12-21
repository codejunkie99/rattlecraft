//! The scalar operations of the shader virtual machine.
//!
//! Each operation has one definition with three uses: constant folding in the compiler, code
//! that runs once for a complete batch, and the loops over a batch of pixels. All three uses
//! therefore give the same bits.
//!
//! Two rules make a shader predictable:
//! - No operation gives NaN or infinity. A result that is too large becomes the largest finite
//!   number. A result that does not exist, for example `0 / 0` or `log(-1)`, becomes 0.
//! - The sign of zero has no effect on a later result.
//!
//! The functions use only basic arithmetic with IEEE rounding, never `f32::sin` or `f32::powf`.
//! The standard functions can differ between platforms, and the compiler cannot vectorize them.

use std::f64::consts::{FRAC_1_PI, FRAC_PI_2, LN_2, LOG2_E, PI};

/// The type of one register.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    F,
    I,
    B,
}

/// A value that a 32-bit register can hold.
pub trait Bits: Copy {
    const KIND: Kind;
    fn load(bits: u32) -> Self;
    fn store(self) -> u32;
}

impl Bits for f32 {
    const KIND: Kind = Kind::F;
    #[inline(always)]
    fn load(bits: u32) -> f32 {
        f32::from_bits(bits)
    }
    #[inline(always)]
    fn store(self) -> u32 {
        self.to_bits()
    }
}

impl Bits for i32 {
    const KIND: Kind = Kind::I;
    #[inline(always)]
    fn load(bits: u32) -> i32 {
        bits as i32
    }
    #[inline(always)]
    fn store(self) -> u32 {
        self as u32
    }
}

/// `true` has all bits set, so a register with `bool` values is also a bit mask.
impl Bits for bool {
    const KIND: Kind = Kind::B;
    #[inline(always)]
    fn load(bits: u32) -> bool {
        bits != 0
    }
    #[inline(always)]
    fn store(self) -> u32 {
        if self { u32::MAX } else { 0 }
    }
}

const MAX: f32 = f32::MAX;
/// 2^23. All larger `f32` values are whole numbers.
const WHOLE: f32 = 8_388_608.0;
/// 1.5 * 2^52. Adding it to a small `f64` rounds the value to a whole number.
const ROUND_F64: f64 = 6_755_399_441_055_744.0;

/// Limits a result to the finite range.
#[inline(always)]
fn fin(x: f32) -> f32 {
    let x = if x < MAX { x } else { MAX };
    if x > -MAX { x } else { -MAX }
}

/// Converts to `f32`, limits the range, and replaces denormal numbers by zero. Denormal numbers
/// make the arithmetic of many processors about 50 times slower.
#[inline(always)]
fn narrow(x: f64) -> f32 {
    let x = if x < MAX as f64 { x } else { MAX as f64 };
    let x = if x > -MAX as f64 { x } else { -MAX as f64 };
    if x.abs() < f32::MIN_POSITIVE as f64 { 0.0 } else { x as f32 }
}

#[inline(always)]
fn floor(x: f32) -> f32 {
    let a = x.abs();
    let r = ((a + WHOLE) - WHOLE).copysign(x);
    let f = r - if r > x { 1.0 } else { 0.0 };
    if a < WHOLE { f } else { x }
}

/// Rounds the magnitude down and keeps the sign.
#[inline(always)]
fn trunc(x: f32) -> f32 {
    floor(x.abs()).copysign(x)
}

/// 2 to the power of `x`, with a relative error below 1e-8. The caller limits the result.
#[inline(always)]
fn exp2_wide(x: f64) -> f64 {
    let x = if x < 1000.0 { x } else { 1000.0 };
    let x = if x > -1000.0 { x } else { -1000.0 };
    let k = x + ROUND_F64;
    let r = x - (k - ROUND_F64);
    let p = 1.0
        + r * (0.6931472028559706
            + r * (0.24022647913499076
                + r * (0.05550332469693668 + r * (0.009618437366415846 + r * (0.0013398874866673732 + r * 0.0001535336063066989)))));
    // The low bits of `k` hold the whole part. The shift moves them into the exponent.
    f64::from_bits(p.to_bits().wrapping_add(k.to_bits() << 52))
}

/// The base 2 logarithm of a positive number, with an error below 1e-10.
#[inline(always)]
fn log2_wide(x: f32) -> f64 {
    // A denormal number has no implicit leading bit, so scale it first.
    let small = x < f32::MIN_POSITIVE;
    let bits = (if small { x * 16_777_216.0 } else { x }).to_bits() as i32;
    let e = bits.wrapping_sub(0x3f35_04f3) >> 23;
    let m = f32::from_bits(bits.wrapping_sub(e << 23) as u32) as f64;
    let f = (m - 1.0) / (m + 1.0);
    let s = f * f;
    let p = 2.885390081790121 + s * (0.961796673291301 + s * (0.5770835935593738 + s * (0.41167226051140654 + s * 0.3407376933610552)));
    (e - if small { 24 } else { 0 }) as f64 + f * p
}

/// The sine of a wide argument. The reduction is exact enough for all `|x|` below 1e9.
#[inline(always)]
fn sin_wide(x: f64) -> f64 {
    let k = x * FRAC_1_PI + ROUND_F64;
    let r = x - (k - ROUND_F64) * PI;
    let r = if r < FRAC_PI_2 { r } else { FRAC_PI_2 };
    let r = if r > -FRAC_PI_2 { r } else { -FRAC_PI_2 };
    let s = r * r;
    let p = r + r
        * s
        * (-0.16666666626150506
            + s * (0.008333331108632557 + s * (-0.00019840868213072502 + s * (2.7525384562351144e-06 + s * -2.3888911370754458e-08))));
    f64::from_bits(p.to_bits() ^ (k.to_bits() << 63))
}

/// The arc tangent for `x` from 0 to 1.
#[inline(always)]
fn atan_unit(x: f64) -> f64 {
    let s = x * x;
    x * (0.9999999976386844
        + s * (-0.33333283690408383
            + s * (0.19998266898706976
                + s * (-0.14261939944987803
                    + s * (0.10942060196382761
                        + s * (-0.08377390324864617
                            + s * (0.057553249450675734 + s * (-0.030805642268136754 + s * (0.010727464783994665 + s * -0.0017540394173430314)))))))))
}

/// The arc sine for `x` from 0 to 0.5.
#[inline(always)]
fn asin_half(x: f64) -> f64 {
    let s = x * x;
    x + x
        * s
        * (0.1666665999171565
            + s * (0.07500504163107645
                + s * (0.04451695875338396 + s * (0.031807691709695315 + s * (0.014438696995892224 + s * 0.03751633057791896)))))
}

/// `(sinh x, cosh x)` for `|x|` up to 90.
#[inline(always)]
fn sinh_cosh(x: f64) -> (f64, f64) {
    let (p, n) = (exp2_wide(x * LOG2_E), exp2_wide(-x * LOG2_E));
    let s = x * x;
    // The difference of two similar numbers loses digits, so use the series near zero.
    let series = x * (1.0 + s * (1.0 / 6.0 + s * (1.0 / 120.0 + s * (1.0 / 5040.0 + s * (1.0 / 362_880.0 + s * (1.0 / 39_916_800.0))))));
    (if x.abs() < 1.0 { series } else { (p - n) * 0.5 }, (p + n) * 0.5)
}

/// One step of the hash: mixes `v` into the state `h`.
#[inline(always)]
fn mix_bits(h: u32, v: u32) -> u32 {
    let x = h ^ v;
    let x = (x ^ (x >> 16)).wrapping_mul(0x85eb_ca6b);
    x ^ (x >> 13)
}

#[inline(always)]
fn cell_hash(x: i32, y: i32, z: i32) -> u32 {
    let h = (x as u32).wrapping_mul(0x8da6_b343) ^ (y as u32).wrapping_mul(0xd816_3841) ^ (z as u32).wrapping_mul(0xcb1a_b31f);
    let h = (h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d);
    h ^ (h >> 14)
}

/// The weight of the second cell corner, with a zero first and second derivative at the corners.
#[inline(always)]
fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

#[inline(always)]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline(always)]
fn flip(x: f32, sign: u32) -> f32 {
    f32::from_bits(x.to_bits() ^ (sign << 31))
}

/// The product of the offset and one of 8 unit vectors.
#[inline(always)]
fn grad2(h: u32, x: f32, y: f32) -> f32 {
    let swap = h & 4 != 0;
    let (u, v) = (if swap { y } else { x }, if swap { x } else { y });
    flip(u, h & 1) * 0.923_879_5 + flip(v, (h >> 1) & 1) * 0.382_683_43
}

/// The product of the offset and one of the 12 edge directions of a cube.
#[inline(always)]
fn grad3(h: u32, x: f32, y: f32, z: f32) -> f32 {
    let h = h & 15;
    let u = if h < 8 { x } else { y };
    let v = if h < 4 {
        y
    } else if h == 12 || h == 14 {
        x
    } else {
        z
    };
    flip(u, h & 1) + flip(v, (h >> 1) & 1)
}

#[inline(always)]
fn unit(x: f32) -> f32 {
    let x = if x > 0.0 { x } else { 0.0 };
    if x < 1.0 { x } else { 1.0 }
}

/// Cell number and position in the cell. A position outside the range of whole `f32` numbers
/// has no fraction, so the limit only prevents an overflow of the cell number.
#[inline(always)]
fn cell(x: f32) -> (i32, f32) {
    let f = floor(x);
    let c = if f < 1.0e9 { f } else { 1.0e9 };
    let c = if c > -1.0e9 { c } else { -1.0e9 };
    (c as i32, x - f)
}

macro_rules! call {
    ($f:path, $a:expr, $b:expr, $c:expr; $x:ident) => {
        Bits::store($f(Bits::load($a)))
    };
    ($f:path, $a:expr, $b:expr, $c:expr; $x:ident $y:ident) => {
        Bits::store($f(Bits::load($a), Bits::load($b)))
    };
    ($f:path, $a:expr, $b:expr, $c:expr; $x:ident $y:ident $z:ident) => {
        Bits::store($f(Bits::load($a), Bits::load($b), Bits::load($c)))
    };
}

macro_rules! map {
    ($f:path, $r:expr, $o:expr; $x:ident) => {
        super::vm::map1($r, $o, $f)
    };
    ($f:path, $r:expr, $o:expr; $x:ident $y:ident) => {
        super::vm::map2($r, $o, $f)
    };
    ($f:path, $r:expr, $o:expr; $x:ident $y:ident $z:ident) => {
        super::vm::map3($r, $o, $f)
    };
}

macro_rules! ops {
    ($($(#[$doc:meta])* $name:ident($($arg:ident: $ty:ty),+) -> $ret:ty $body:block)+) => {
        /// An operation with 1 to 3 operands and one result.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[repr(u8)]
        pub enum Op { $($(#[$doc])* $name,)+ }

        #[allow(non_snake_case)]
        pub mod f {
            use super::*;
            $($(#[$doc])* #[inline(always)] pub fn $name($($arg: $ty),+) -> $ret $body)+
        }

        impl Op {
            #[cfg(test)]
            pub const ALL: &'static [Op] = &[$(Op::$name),+];

            pub fn args(self) -> &'static [Kind] {
                match self { $(Op::$name => &[$(<$ty as Bits>::KIND),+],)+ }
            }

            pub fn result(self) -> Kind {
                match self { $(Op::$name => <$ret as Bits>::KIND,)+ }
            }

            /// Runs the operation on one value. Unused operands have no effect.
            pub fn eval(self, a: u32, b: u32, c: u32) -> u32 {
                match self { $(Op::$name => call!(f::$name, a, b, c; $($arg)+),)+ }
            }

            /// Runs the operation on a batch of values.
            #[inline(always)]
            pub(super) fn run(self, regs: &mut super::vm::Regs, inst: &super::vm::Inst) {
                match self { $(Op::$name => map!(f::$name, regs, inst; $($arg)+),)+ }
            }
        }
    };
}

ops! {
    /// Copies a value of any kind.
    Mov(a: i32) -> i32 { a }
    /// Takes the bits of `a` where the mask is set, and the bits of `b` elsewhere.
    Sel(m: i32, a: i32, b: i32) -> i32 { (m & a) | (!m & b) }

    AddF(a: f32, b: f32) -> f32 { fin(a + b) }
    SubF(a: f32, b: f32) -> f32 { fin(a - b) }
    MulF(a: f32, b: f32) -> f32 { fin(a * b) }
    /// `x / 0` is the largest number with the sign of `x`, and `0 / 0` is 0.
    DivF(a: f32, b: f32) -> f32 {
        let zero = if a > 0.0 { MAX } else if a < 0.0 { -MAX } else { 0.0 };
        let q = fin(a / b);
        if b == 0.0 { zero } else { q }
    }
    /// The remainder with the sign of `b`. The remainder for `b = 0` is 0.
    ModF(a: f32, b: f32) -> f32 {
        let r = a - b * floor(a / b);
        // Rounding can give the divisor itself, which is outside the range.
        let r = if r == b { 0.0 } else { r };
        if b == 0.0 { 0.0 } else { fin(r) }
    }
    MinF(a: f32, b: f32) -> f32 { if a < b { a } else { b } }
    MaxF(a: f32, b: f32) -> f32 { if a > b { a } else { b } }
    /// `a * b + c`, with two rounding steps.
    MadF(a: f32, b: f32, c: f32) -> f32 { fin(a * b + c) }
    MixF(a: f32, b: f32, t: f32) -> f32 { fin(a * (1.0 - t) + b * t) }
    /// If `lo > hi`, the result is `hi`.
    ClampF(x: f32, lo: f32, hi: f32) -> f32 {
        let x = if x > lo { x } else { lo };
        if x < hi { x } else { hi }
    }
    SatF(x: f32) -> f32 { unit(x) }
    StepF(edge: f32, x: f32) -> f32 { if x < edge { 0.0 } else { 1.0 } }
    SmoothF(e0: f32, e1: f32, x: f32) -> f32 {
        let t = unit(DivF(fin(x - e0), fin(e1 - e0)));
        t * t * (3.0 - 2.0 * t)
    }

    NegF(x: f32) -> f32 { -x }
    AbsF(x: f32) -> f32 { x.abs() }
    SignF(x: f32) -> f32 { (if x > 0.0 { 1.0 } else { 0.0 }) - (if x < 0.0 { 1.0 } else { 0.0 }) }
    FloorF(x: f32) -> f32 { floor(x) }
    CeilF(x: f32) -> f32 { -floor(-x) }
    /// Rounds a half away from zero.
    RoundF(x: f32) -> f32 {
        let r = trunc(x.abs() + 0.499_999_97).copysign(x);
        if x.abs() < WHOLE { r } else { x }
    }
    TruncF(x: f32) -> f32 { trunc(x) }
    /// The result is always below 1, also for a very small negative number.
    FractF(x: f32) -> f32 { MinF(x - floor(x), 0.999_999_94) }
    /// The square root of a negative number is 0.
    SqrtF(x: f32) -> f32 { (if x > 0.0 { x } else { 0.0 }).sqrt() }
    RsqrtF(x: f32) -> f32 { DivF(1.0, SqrtF(x)) }

    ExpF(x: f32) -> f32 { narrow(exp2_wide(x as f64 * LOG2_E)) }
    Exp2F(x: f32) -> f32 { narrow(exp2_wide(x as f64)) }
    /// `log(0)` is the smallest number, and the logarithm of a negative number is 0.
    LogF(x: f32) -> f32 {
        let r = (log2_wide(x) * LN_2) as f32;
        if x > 0.0 { r } else if x == 0.0 { -MAX } else { 0.0 }
    }
    Log2F(x: f32) -> f32 {
        let r = log2_wide(x) as f32;
        if x > 0.0 { r } else if x == 0.0 { -MAX } else { 0.0 }
    }
    /// A negative base needs a whole exponent. Other exponents give 0.
    PowF(x: f32, y: f32) -> f32 {
        let r = narrow(exp2_wide(log2_wide(x.abs()) * y as f64));
        let whole = floor(y) == y;
        let odd = floor(y * 0.5) * 2.0 != y;
        let negative = if whole { if odd { -r } else { r } } else { 0.0 };
        let zero = if y > 0.0 { 0.0 } else { MAX };
        let r = if x > 0.0 { r } else if x < 0.0 { negative } else { zero };
        if y == 0.0 { 1.0 } else { r }
    }
    CbrtF(x: f32) -> f32 {
        let r = narrow(exp2_wide(log2_wide(x.abs()) * (1.0 / 3.0))).copysign(x);
        if x == 0.0 { 0.0 } else { r }
    }

    SinF(x: f32) -> f32 { sin_wide(x as f64) as f32 }
    CosF(x: f32) -> f32 { sin_wide(x as f64 + FRAC_PI_2) as f32 }
    TanF(x: f32) -> f32 {
        let c = sin_wide(x as f64 + FRAC_PI_2);
        let t = sin_wide(x as f64) / (if c == 0.0 { 1.0e-300 } else { c });
        narrow(t)
    }
    /// The input is limited to the range -1 to 1, because rounding often gives a little more.
    AsinF(x: f32) -> f32 {
        let a = unit(x.abs()) as f64;
        let big = a > 0.5;
        let r = asin_half(if big { ((1.0 - a) * 0.5).sqrt() } else { a });
        ((if big { FRAC_PI_2 - 2.0 * r } else { r }) as f32).copysign(x)
    }
    AcosF(x: f32) -> f32 {
        let a = unit(x.abs()) as f64;
        let big = a > 0.5;
        let r = asin_half(if big { ((1.0 - a) * 0.5).sqrt() } else { a });
        let positive = if big { 2.0 * r } else { FRAC_PI_2 - r };
        (if x < 0.0 { PI - positive } else { positive }) as f32
    }
    AtanF(x: f32) -> f32 {
        let a = x.abs() as f64;
        let big = a > 1.0;
        let r = atan_unit(if big { 1.0 / a } else { a });
        ((if big { FRAC_PI_2 - r } else { r }) as f32).copysign(x)
    }
    /// The angle of the vector `(x, y)`. The angle of the zero vector is 0.
    Atan2F(y: f32, x: f32) -> f32 {
        let (ax, ay) = (x.abs() as f64, y.abs() as f64);
        let steep = ay > ax;
        let (lo, hi) = (if steep { ax } else { ay }, if steep { ay } else { ax });
        let r = atan_unit(lo / (if hi == 0.0 { 1.0 } else { hi }));
        let r = if steep { FRAC_PI_2 - r } else { r };
        let r = if x < 0.0 { PI - r } else { r };
        (if y < 0.0 { -r } else { r }) as f32
    }
    SinhF(x: f32) -> f32 { narrow(sinh_cosh(ClampF(x, -90.0, 90.0) as f64).0) }
    CoshF(x: f32) -> f32 { narrow(sinh_cosh(ClampF(x, -90.0, 90.0) as f64).1) }
    TanhF(x: f32) -> f32 {
        let (s, c) = sinh_cosh(ClampF(x, -20.0, 20.0) as f64);
        (s / c) as f32
    }

    /// Converts one sRGB channel to linear light. Negative values mirror the curve.
    LinearF(x: f32) -> f32 {
        let a = x.abs();
        let hi = narrow(exp2_wide(2.4 * log2_wide(((a as f64 + 0.055) / 1.055) as f32)));
        (if a <= 0.04045 { a / 12.92 } else { hi }).copysign(x)
    }
    /// Converts one channel of linear light to sRGB.
    SrgbF(x: f32) -> f32 {
        let a = x.abs();
        let hi = narrow(1.055 * exp2_wide(log2_wide(a) * (1.0 / 2.4)) - 0.055);
        (if a <= 0.003_130_8 { a * 12.92 } else { hi }).copysign(x)
    }

    LtF(a: f32, b: f32) -> bool { a < b }
    LeF(a: f32, b: f32) -> bool { a <= b }
    EqF(a: f32, b: f32) -> bool { a == b }
    NeF(a: f32, b: f32) -> bool { a != b }

    AddI(a: i32, b: i32) -> i32 { a.wrapping_add(b) }
    SubI(a: i32, b: i32) -> i32 { a.wrapping_sub(b) }
    MulI(a: i32, b: i32) -> i32 { a.wrapping_mul(b) }
    /// Rounds toward zero. A division by zero gives 0.
    DivI(a: i32, b: i32) -> i32 { if b == 0 { 0 } else { a.wrapping_div(b) } }
    /// The remainder has the sign of `a`. The remainder for `b = 0` is 0.
    RemI(a: i32, b: i32) -> i32 { if b == 0 { 0 } else { a.wrapping_rem(b) } }
    /// The remainder has the sign of `b`. The remainder for `b = 0` is 0.
    ModI(a: i32, b: i32) -> i32 {
        let r = RemI(a, b);
        if r != 0 && (r ^ b) < 0 { r.wrapping_add(b) } else { r }
    }
    MinI(a: i32, b: i32) -> i32 { if a < b { a } else { b } }
    MaxI(a: i32, b: i32) -> i32 { if a > b { a } else { b } }
    ClampI(x: i32, lo: i32, hi: i32) -> i32 {
        let x = if x > lo { x } else { lo };
        if x < hi { x } else { hi }
    }
    NegI(x: i32) -> i32 { x.wrapping_neg() }
    AbsI(x: i32) -> i32 { x.wrapping_abs() }
    SignI(x: i32) -> i32 { (x > 0) as i32 - (x < 0) as i32 }
    NotI(x: i32) -> i32 { !x }
    AndI(a: i32, b: i32) -> i32 { a & b }
    OrI(a: i32, b: i32) -> i32 { a | b }
    XorI(a: i32, b: i32) -> i32 { a ^ b }
    /// Only the low 5 bits of the distance count.
    ShlI(a: i32, b: i32) -> i32 { a.wrapping_shl(b as u32) }
    ShrI(a: i32, b: i32) -> i32 { a.wrapping_shr(b as u32) }
    LtI(a: i32, b: i32) -> bool { a < b }
    LeI(a: i32, b: i32) -> bool { a <= b }
    EqI(a: i32, b: i32) -> bool { a == b }
    NeI(a: i32, b: i32) -> bool { a != b }

    NotB(a: bool) -> bool { !a }
    AndB(a: bool, b: bool) -> bool { a & b }
    AndNotB(a: bool, b: bool) -> bool { a & !b }
    OrB(a: bool, b: bool) -> bool { a | b }
    XorB(a: bool, b: bool) -> bool { a ^ b }

    IntToF(x: i32) -> f32 { x as f32 }
    /// Removes the fraction. A value outside the range gives the nearest `int`.
    FToInt(x: f32) -> i32 { x as i32 }
    BoolToF(x: bool) -> f32 { if x { 1.0 } else { 0.0 } }
    BoolToInt(x: bool) -> i32 { x as i32 }

    /// Mixes one number into a hash state.
    HashMix(h: i32, x: f32) -> i32 { mix_bits(h as u32, (x + 0.0).to_bits()) as i32 }
    /// Converts a hash state to a number from 0 to 1, without 1.
    HashF(h: i32) -> f32 {
        let x = (h as u32).wrapping_mul(0xc2b2_ae35);
        let x = x ^ (x >> 16);
        (x >> 8) as i32 as f32 * (1.0 / 16_777_216.0)
    }
    /// Gradient noise from -1 to 1.
    Noise1(x: f32) -> f32 {
        let (i, f) = cell(x);
        let slope = |i: i32| (cell_hash(i, 0, 0) >> 8) as i32 as f32 * (1.0 / 8_388_608.0) - 1.0;
        2.0 * lerp(slope(i) * f, slope(i.wrapping_add(1)) * (f - 1.0), fade(f))
    }
    Noise2(x: f32, y: f32) -> f32 {
        let ((ix, fx), (iy, fy)) = (cell(x), cell(y));
        let (jx, jy) = (ix.wrapping_add(1), iy.wrapping_add(1));
        let (u, v) = (fade(fx), fade(fy));
        let a = lerp(grad2(cell_hash(ix, iy, 0), fx, fy), grad2(cell_hash(jx, iy, 0), fx - 1.0, fy), u);
        let b = lerp(grad2(cell_hash(ix, jy, 0), fx, fy - 1.0), grad2(cell_hash(jx, jy, 0), fx - 1.0, fy - 1.0), u);
        // Unit gradients give at most half the diagonal of the cell.
        ClampF(lerp(a, b, v) * std::f32::consts::SQRT_2, -1.0, 1.0)
    }
    Noise3(x: f32, y: f32, z: f32) -> f32 {
        let ((ix, fx), (iy, fy), (iz, fz)) = (cell(x), cell(y), cell(z));
        let (jx, jy, jz) = (ix.wrapping_add(1), iy.wrapping_add(1), iz.wrapping_add(1));
        let (u, v, w) = (fade(fx), fade(fy), fade(fz));
        let (gx, gy, gz) = (fx - 1.0, fy - 1.0, fz - 1.0);
        let a = lerp(grad3(cell_hash(ix, iy, iz), fx, fy, fz), grad3(cell_hash(jx, iy, iz), gx, fy, fz), u);
        let b = lerp(grad3(cell_hash(ix, jy, iz), fx, gy, fz), grad3(cell_hash(jx, jy, iz), gx, gy, fz), u);
        let c = lerp(grad3(cell_hash(ix, iy, jz), fx, fy, gz), grad3(cell_hash(jx, iy, jz), gx, fy, gz), u);
        let d = lerp(grad3(cell_hash(ix, jy, jz), fx, gy, gz), grad3(cell_hash(jx, jy, jz), gx, gy, gz), u);
        ClampF(lerp(lerp(a, b, v), lerp(c, d, v), w) * 0.964_921_4, -1.0, 1.0)
    }
}

impl Op {
    /// True if the first two operands can change places.
    pub fn commutes(self) -> bool {
        use Op::*;
        matches!(self, AddF | MulF | MadF | MinF | MaxF | EqF | NeF | AddI | MulI | MinI | MaxI | AndI | OrI | XorI | EqI | NeI | AndB | OrB | XorB)
    }

    /// The approximate cost of one batch, relative to an addition.
    pub fn cost(self) -> u32 {
        use Op::*;
        match self {
            PowF | CbrtF | LinearF | SrgbF | TanF | SinhF | CoshF | TanhF | Noise3 => 30,
            ExpF | Exp2F | LogF | Log2F | SinF | CosF | AsinF | AcosF | AtanF | Atan2F | Noise1 | Noise2 => 12,
            DivF | ModF | SmoothF | SqrtF | RsqrtF | DivI | RemI | ModI | HashMix | HashF => 3,
            _ => 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_operation_gives_nan_or_infinity() {
        let values = [0.0f32, -0.0, 1.0, -1.0, 0.5, 2.5, f32::MAX, f32::MIN, f32::MIN_POSITIVE, 1.0e-40, 1.0e20, -1.0e20];
        for op in Op::ALL {
            let bits = |k: usize, v: f32| match op.args().get(k) {
                Some(Kind::I) => v as i32 as u32,
                Some(Kind::B) => {
                    if v > 0.0 {
                        u32::MAX
                    } else {
                        0
                    }
                }
                _ => v.to_bits(),
            };
            for a in values {
                for b in values {
                    for c in values {
                        let r = op.eval(bits(0, a), bits(1, b), bits(2, c));
                        assert!(op.result() != Kind::F || f32::from_bits(r).is_finite(), "{op:?} of {a}, {b}, {c}");
                    }
                }
            }
        }
    }
}
