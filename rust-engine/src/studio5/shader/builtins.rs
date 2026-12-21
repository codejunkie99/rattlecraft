//! The names that every shader knows: functions, inputs and constants.
//!
//! The checker uses these tables to resolve names. The editor uses the same tables for the
//! completion list and for help texts.

use super::ops::Op;

/// A function that works on each component. All arguments have the same number of components,
/// or one component.
pub struct Map {
    pub name: &'static str,
    pub args: usize,
    pub float: Op,
    /// The operation for `int` arguments, if there is one.
    pub int: Option<Op>,
}

const fn map(name: &'static str, args: usize, float: Op, int: Option<Op>) -> Map {
    Map { name, args, float, int }
}

pub const MAPS: &[Map] = &[
    map("sin", 1, Op::SinF, None),
    map("cos", 1, Op::CosF, None),
    map("tan", 1, Op::TanF, None),
    map("asin", 1, Op::AsinF, None),
    map("acos", 1, Op::AcosF, None),
    map("atan", 1, Op::AtanF, None),
    map("atan", 2, Op::Atan2F, None),
    map("atan2", 2, Op::Atan2F, None),
    map("sinh", 1, Op::SinhF, None),
    map("cosh", 1, Op::CoshF, None),
    map("tanh", 1, Op::TanhF, None),
    map("pow", 2, Op::PowF, None),
    map("exp", 1, Op::ExpF, None),
    map("log", 1, Op::LogF, None),
    map("exp2", 1, Op::Exp2F, None),
    map("log2", 1, Op::Log2F, None),
    map("sqrt", 1, Op::SqrtF, None),
    map("cbrt", 1, Op::CbrtF, None),
    map("inversesqrt", 1, Op::RsqrtF, None),
    map("abs", 1, Op::AbsF, Some(Op::AbsI)),
    map("sign", 1, Op::SignF, Some(Op::SignI)),
    map("floor", 1, Op::FloorF, None),
    map("ceil", 1, Op::CeilF, None),
    map("round", 1, Op::RoundF, None),
    map("trunc", 1, Op::TruncF, None),
    map("fract", 1, Op::FractF, None),
    map("mod", 2, Op::ModF, Some(Op::ModI)),
    map("min", 2, Op::MinF, Some(Op::MinI)),
    map("max", 2, Op::MaxF, Some(Op::MaxI)),
    map("clamp", 3, Op::ClampF, Some(Op::ClampI)),
    map("saturate", 1, Op::SatF, None),
    map("mix", 3, Op::MixF, None),
    map("lerp", 3, Op::MixF, None),
    map("step", 2, Op::StepF, None),
    map("smoothstep", 3, Op::SmoothF, None),
    map("srgbToLinear", 1, Op::LinearF, None),
    map("linearToSrgb", 1, Op::SrgbF, None),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Function,
    Input,
    Constant,
}

/// The help text for a name.
pub struct Doc {
    pub name: &'static str,
    pub class: Class,
    /// The type of an input, or the arguments and the result of a function.
    pub form: &'static str,
    pub text: &'static str,
}

const fn f(name: &'static str, form: &'static str, text: &'static str) -> Doc {
    Doc { name, class: Class::Function, form, text }
}

const fn i(name: &'static str, form: &'static str, text: &'static str) -> Doc {
    Doc { name, class: Class::Input, form, text }
}

const fn c(name: &'static str, text: &'static str) -> Doc {
    Doc { name, class: Class::Constant, form: "float", text }
}

/// In a form, `T` is `float`, `vec2`, `vec3` or `vec4`.
pub const DOCS: &[Doc] = &[
    i("color", "vec4", "The result of the pass. It starts as the pixel of the input image."),
    i("coord", "vec2", "The position of the pixel. The center of the first pixel is (0.5, 0.5)."),
    i("uv", "vec2", "The position from 0 to 1."),
    i("size", "vec2", "The size of the image in pixels."),
    i("time", "float", "The time in seconds, from the command."),
    i("seed", "int", "The number for random patterns, from the command."),
    i("foreground", "vec4", "The foreground color of the editor."),
    i("background", "vec4", "The background color of the editor."),
    i("origin", "vec2", "The position of the image in the document, in pixels."),
    i("pixelScale", "float", "The scale of a preview. It is 1 in the final result."),
    c("PI", "3.14159265"),
    c("TAU", "2 * PI, one full turn"),
    c("E", "2.71828183"),
    f("src", "vec4 src(vec2 p)", "The input image of the pass at a position in pixels, with bilinear interpolation."),
    f("srcNearest", "vec4 srcNearest(vec2 p)", "The pixel of the input image that contains the position."),
    f("original", "vec4 original(vec2 p)", "The image before the first pass."),
    f("tex", "vec4 tex(name, vec2 p)", "A texture or the result of an earlier pass at a position in pixels."),
    f("texNearest", "vec4 texNearest(name, vec2 p)", "The pixel of an image that contains the position."),
    f("texSize", "vec2 texSize(name)", "The size of an image in pixels."),
    f("fetch", "vec4 fetch(name, int x, int y)", "The pixel in column x and row y of an image."),
    f("convolve", "vec4 convolve(kernel, name, vec2 p)", "The weighted sum of the neighbours. The image and the position are optional."),
    f("convolveX", "vec4 convolveX(kernel, name, vec2 p)", "Applies a kernel with one axis to a row."),
    f("convolveY", "vec4 convolveY(kernel, name, vec2 p)", "Applies a kernel with one axis to a column."),
    f("blend", "vec4 blend(\"mode\", vec4 base, vec4 top)", "Blends two colors with a blend mode of the layers. It also takes vec3 colors."),
    f("sin", "T sin(T angle)", "The sine of an angle in radians."),
    f("cos", "T cos(T angle)", "The cosine of an angle in radians."),
    f("tan", "T tan(T angle)", "The tangent of an angle in radians."),
    f("asin", "T asin(T x)", "The arc sine. The input is limited to the range -1 to 1."),
    f("acos", "T acos(T x)", "The arc cosine. The input is limited to the range -1 to 1."),
    f("atan", "T atan(T y, T x)", "The angle of the vector (x, y), or with one argument the arc tangent."),
    f("atan2", "T atan2(T y, T x)", "The angle of the vector (x, y)."),
    f("sinh", "T sinh(T x)", "The hyperbolic sine."),
    f("cosh", "T cosh(T x)", "The hyperbolic cosine."),
    f("tanh", "T tanh(T x)", "The hyperbolic tangent."),
    f("radians", "T radians(T degrees)", "Converts degrees to radians."),
    f("degrees", "T degrees(T radians)", "Converts radians to degrees."),
    f("pow", "T pow(T x, T y)", "x to the power of y. A negative x needs a whole y."),
    f("exp", "T exp(T x)", "e to the power of x."),
    f("log", "T log(T x)", "The natural logarithm."),
    f("exp2", "T exp2(T x)", "2 to the power of x."),
    f("log2", "T log2(T x)", "The logarithm with base 2."),
    f("sqrt", "T sqrt(T x)", "The square root. The root of a negative number is 0."),
    f("cbrt", "T cbrt(T x)", "The cube root."),
    f("inversesqrt", "T inversesqrt(T x)", "1 / sqrt(x)."),
    f("abs", "T abs(T x)", "The value without its sign. It also takes int."),
    f("sign", "T sign(T x)", "-1, 0 or 1. It also takes int."),
    f("floor", "T floor(T x)", "The next lower whole number."),
    f("ceil", "T ceil(T x)", "The next higher whole number."),
    f("round", "T round(T x)", "The nearest whole number."),
    f("trunc", "T trunc(T x)", "Removes the fraction."),
    f("fract", "T fract(T x)", "The fraction x - floor(x)."),
    f("mod", "T mod(T x, T y)", "The remainder with the sign of y. It also takes int."),
    f("min", "T min(T a, T b)", "The smaller value. It also takes int."),
    f("max", "T max(T a, T b)", "The larger value. It also takes int."),
    f("clamp", "T clamp(T x, T low, T high)", "Limits x to a range. It also takes int."),
    f("saturate", "T saturate(T x)", "Limits x to the range 0 to 1."),
    f("mix", "T mix(T a, T b, T t)", "a for t = 0, b for t = 1, and a linear change between them."),
    f("lerp", "T lerp(T a, T b, T t)", "Another name of mix."),
    f("step", "T step(T edge, T x)", "0 if x < edge, else 1."),
    f("smoothstep", "T smoothstep(T a, T b, T x)", "A smooth change from 0 at a to 1 at b."),
    f("length", "float length(T v)", "The length of a vector."),
    f("distance", "float distance(T a, T b)", "The distance of two points."),
    f("dot", "float dot(T a, T b)", "The dot product."),
    f("cross", "vec3 cross(vec3 a, vec3 b)", "The cross product."),
    f("normalize", "T normalize(T v)", "The vector with the length 1. The zero vector stays 0."),
    f("reflect", "T reflect(T v, T normal)", "Mirrors a vector at a surface."),
    f("refract", "T refract(T v, T normal, float ratio)", "Bends a vector at a surface. It takes vec2 or vec3."),
    f("rotate", "vec2 rotate(vec2 p, float angle)", "Turns a point around (0, 0). The angle is in radians."),
    f("transpose", "mat3 transpose(mat3 m)", "Exchanges rows and columns."),
    f("determinant", "float determinant(mat3 m)", "The determinant."),
    f("inverse", "mat3 inverse(mat3 m)", "The inverse matrix."),
    f("luma", "float luma(vec3 rgb)", "The brightness of a color: 0.2126 r + 0.7152 g + 0.0722 b."),
    f("rgbToHsv", "vec3 rgbToHsv(vec3 rgb)", "Hue, saturation and value, each from 0 to 1."),
    f("hsvToRgb", "vec3 hsvToRgb(vec3 hsv)", "The color for hue, saturation and value."),
    f("rgbToHsl", "vec3 rgbToHsl(vec3 rgb)", "Hue, saturation and lightness, each from 0 to 1."),
    f("hslToRgb", "vec3 hslToRgb(vec3 hsl)", "The color for hue, saturation and lightness."),
    f("rgbToOklab", "vec3 rgbToOklab(vec3 rgb)", "Lightness, green-red and blue-yellow of an sRGB color."),
    f("oklabToRgb", "vec3 oklabToRgb(vec3 lab)", "The sRGB color for an Oklab color."),
    f("srgbToLinear", "T srgbToLinear(T x)", "Converts sRGB channels to linear light."),
    f("linearToSrgb", "T linearToSrgb(T x)", "Converts linear light to sRGB channels."),
    f("premul", "vec4 premul(vec4 c)", "Multiplies the color channels by alpha."),
    f("unpremul", "vec4 unpremul(vec4 c)", "Divides the color channels by alpha."),
    f("hash", "float hash(T p)", "A random number from 0 to 1 that depends only on p. p can also be an int."),
    f("hash2", "vec2 hash2(T p)", "Two random numbers."),
    f("hash3", "vec3 hash3(T p)", "Three random numbers."),
    f("hash4", "vec4 hash4(T p)", "Four random numbers."),
    f("noise", "float noise(T p)", "Smooth noise from 0 to 1. p is float, vec2 or vec3. One cell has the size 1."),
    f("snoise", "float snoise(T p)", "Smooth noise from -1 to 1."),
    f("fbm", "float fbm(T p, int octaves)", "The sum of several sizes of snoise, from -1 to 1."),
];

pub fn doc(name: &str) -> Option<&'static Doc> {
    DOCS.iter().find(|d| d.name == name)
}

/// The replacement for a function of another shader language.
pub fn foreign_function(name: &str) -> Option<&'static str> {
    Some(match name {
        "texture" | "texture2D" | "texture2DLod" | "textureLod" | "sample" | "sampler" | "Sample" => {
            "Use `src(p)` for the input image and `tex(name, p)` for another image. The position is in pixels: `uv * size`."
        }
        "texelFetch" => "Use `fetch(name, x, y)`.",
        "textureSize" => "Use `size` or `texSize(name)`.",
        "frac" => "Use `fract`.",
        "fmod" => "Use `mod`.",
        "mul" => "Use the operator `*`.",
        "rsqrt" => "Use `inversesqrt`.",
        "mad" | "fma" => "Write `a * b + c`.",
        "rand" | "random" | "rnd" => "Use `hash(coord)` for a random number and `noise(p)` for smooth noise.",
        "perlin" | "simplex" | "cnoise" => "Use `snoise(p)`.",
        "dFdx" | "ddx" => "Use the difference `src(coord + vec2(1.0, 0.0)) - src(coord)`.",
        "dFdy" | "ddy" => "Use the difference `src(coord + vec2(0.0, 1.0)) - src(coord)`.",
        "fwidth" => "The width of one pixel is 1.0 in `coord` and `1.0 / size.x` in `uv`.",
        "ivec2" | "float2" | "half2" => "Use `vec2`.",
        "ivec3" | "float3" | "half3" => "Use `vec3`.",
        "ivec4" | "float4" | "half4" => "Use `vec4`.",
        "mat2" => "Use `rotate(p, angle)` to turn a point.",
        "mat4" | "float3x3" => "The language has the matrix type `mat3`.",
        "lum" | "luminance" | "grayscale" | "gray" => "Use `luma(color.rgb)`.",
        "rgb2hsv" => "Use `rgbToHsv`.",
        "hsv2rgb" => "Use `hsvToRgb`.",
        "outerProduct" | "matrixCompMult" | "faceforward" | "isnan" | "isinf" => "The language does not have this function.",
        "sincos" => "Use `sin` and `cos`.",
        "uint" => "Use `int`.",
        _ => return None,
    })
}

/// The replacement for a variable of another shader language, or of the old shader language.
pub fn foreign_name(name: &str) -> Option<&'static str> {
    Some(match name {
        "r" | "red" | "R" => "Use `color.r`.",
        "g" | "green" | "G" => "Use `color.g`.",
        "b" | "blue" | "B" => "Use `color.b`.",
        "a" | "alpha" | "A" => "Use `color.a`.",
        "x" | "X" => "Use `uv.x` for the position from 0 to 1, or `coord.x` for the position in pixels.",
        "y" | "Y" => "Use `uv.y` for the position from 0 to 1, or `coord.y` for the position in pixels.",
        "iTime" | "iGlobalTime" | "u_time" | "uTime" => "Use `time`.",
        "iResolution" | "u_resolution" | "resolution" | "RENDERSIZE" => "Use `size`.",
        "fragCoord" | "gl_FragCoord" => "Use `coord`.",
        "gl_FragColor" | "fragColor" | "FragColor" | "outColor" | "o_color" => "Assign to `color`.",
        "vUv" | "v_uv" | "texCoord" | "v_texCoord" | "isf_FragNormCoord" => "Use `uv`.",
        "iChannel0" | "u_texture" | "inputImage" => "Use `src(p)`. The position is in pixels: `uv * size`.",
        "iChannel1" | "iChannel2" | "iChannel3" => "Declare a second image with `texture name \"Label\";`.",
        "iFrame" | "frame" => "Use `time` or `seed`.",
        "width" => "Use `size.x`.",
        "height" => "Use `size.y`.",
        "pi" | "M_PI" => "Use `PI`.",
        "resultColor" | "result" | "output" => "The result of a pass is `color`.",
        _ => return None,
    })
}
