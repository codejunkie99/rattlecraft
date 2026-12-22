//! The checked form of a shader program. All names are resolved and each expression has a type.

use std::fmt;

use super::diag::Span;
use super::ops::{Kind, Op};
use super::parser::{Base, TYPES};
use crate::studio5::params::Unit;

/// A type of the language. `len` is the array length, or 0 for a type that is not an array.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Ty {
    pub base: Base,
    pub len: u16,
}

impl Ty {
    pub const FLOAT: Ty = Ty::of(Base::Float);
    pub const INT: Ty = Ty::of(Base::Int);
    pub const BOOL: Ty = Ty::of(Base::Bool);
    pub const VEC2: Ty = Ty::of(Base::Vec2);
    pub const VEC3: Ty = Ty::of(Base::Vec3);
    pub const VEC4: Ty = Ty::of(Base::Vec4);
    pub const MAT3: Ty = Ty::of(Base::Mat3);

    pub const fn of(base: Base) -> Ty {
        Ty { base, len: 0 }
    }

    /// The `float` type with `n` components: `float`, `vec2`, `vec3` or `vec4`.
    pub fn floats(n: usize) -> Ty {
        match n {
            2 => Ty::VEC2,
            3 => Ty::VEC3,
            4 => Ty::VEC4,
            9 => Ty::MAT3,
            _ => Ty::FLOAT,
        }
    }

    /// The kind of register that holds one component.
    pub fn kind(self) -> Kind {
        match self.base {
            Base::Int => Kind::I,
            Base::Bool => Kind::B,
            _ => Kind::F,
        }
    }

    pub fn is_array(self) -> bool {
        self.len > 0
    }

    pub fn element(self) -> Ty {
        Ty::of(self.base)
    }

    /// The number of components of one element.
    pub fn width(self) -> usize {
        match self.base {
            Base::Float | Base::Int | Base::Bool => 1,
            Base::Vec2 => 2,
            Base::Vec3 => 3,
            Base::Vec4 => 4,
            Base::Mat3 => 9,
        }
    }

    /// The number of components of the complete value.
    pub fn size(self) -> usize {
        self.width() * self.len.max(1) as usize
    }

    /// True for `vec2`, `vec3` and `vec4`.
    pub fn is_vector(self) -> bool {
        !self.is_array() && matches!(self.base, Base::Vec2 | Base::Vec3 | Base::Vec4)
    }

    pub fn is_scalar(self) -> bool {
        !self.is_array() && self.width() == 1
    }

    /// True for `float` and the vectors.
    pub fn is_floats(self) -> bool {
        self == Ty::FLOAT || self.is_vector()
    }
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = TYPES.iter().find(|t| t.1 == self.base).map_or("?", |t| t.0);
        if self.is_array() { write!(f, "{name}[{}]", self.len) } else { f.write_str(name) }
    }
}

/// A value that the program gets from outside. Each input is one component.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Input {
    CoordX,
    CoordY,
    SizeX,
    SizeY,
    Time,
    Seed,
    Foreground(u8),
    Background(u8),
    OriginX,
    OriginY,
    PixelScale,
    /// Component of a parameter.
    Param(u16, u8),
    ImageW(Image),
    ImageH(Image),
    /// The position in a kernel, relative to its center.
    KernelX,
    KernelY,
}

/// An image that the program can read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Image {
    /// The result of the pass before the current pass, or the input of the program.
    Source,
    Original,
    Texture(u16),
    Pass(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Axis {
    /// The kernel as it is.
    Both,
    X,
    Y,
}

/// Functions that the compiler expands itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Func {
    Dot,
    Length,
    Distance,
    Cross,
    Normalize,
    Reflect,
    Rotate,
    MatVec,
    VecMat,
    MatMat,
    Transpose,
    Determinant,
    Inverse,
    /// All components are equal.
    Equal,
    Hash,
    /// Gradient noise from -1 to 1.
    Noise,
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub ty: Ty,
    pub kind: ExprKind,
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    /// The bits of all components.
    Const(Vec<u32>),
    Input(Vec<Input>),
    /// A constant of the program that is not known before the run.
    Global(u16),
    Var(u16),
    /// The operation for each component. An operand with one component applies to all.
    Map(Op, Vec<Expr>),
    Func(Func, Vec<Expr>),
    Call(u16, Vec<Expr>, Span),
    /// All components of all parts.
    Pack(Vec<Expr>),
    /// Some components of a value.
    Pick(Box<Expr>, Vec<u16>),
    /// One of several equal parts of a value: an array element, a matrix column or a component.
    Index(Box<Expr>, Box<Expr>),
    Select(Box<[Expr; 3]>),
    Sample {
        image: Image,
        nearest: bool,
        pos: Box<Expr>,
        span: Span,
    },
    /// The size in pixels of an image.
    ImageSize(Image, Span),
    Convolve {
        kernel: u16,
        axis: Axis,
        image: Image,
        pos: Box<Expr>,
        span: Span,
    },
}

impl Expr {
    pub fn new(ty: Ty, kind: ExprKind) -> Expr {
        Expr { ty, kind }
    }

    pub fn float(v: f32) -> Expr {
        Expr::new(Ty::FLOAT, ExprKind::Const(vec![v.to_bits()]))
    }

    pub fn int(v: i32) -> Expr {
        Expr::new(Ty::INT, ExprKind::Const(vec![v as u32]))
    }

    pub fn bool(v: bool) -> Expr {
        Expr::new(Ty::BOOL, ExprKind::Const(vec![if v { u32::MAX } else { 0 }]))
    }

    /// A value with all components 0 or `false`.
    pub fn zero(ty: Ty) -> Expr {
        Expr::new(ty, ExprKind::Const(vec![0; ty.size()]))
    }

    pub fn var(ty: Ty, id: u16) -> Expr {
        Expr::new(ty, ExprKind::Var(id))
    }

    pub fn coord() -> Expr {
        Expr::new(Ty::VEC2, ExprKind::Input(vec![Input::CoordX, Input::CoordY]))
    }

    pub fn map(ty: Ty, op: Op, args: Vec<Expr>) -> Expr {
        Expr::new(ty, ExprKind::Map(op, args))
    }

    pub fn pick(self, ty: Ty, list: Vec<u16>) -> Expr {
        Expr::new(ty, ExprKind::Pick(Box::new(self), list))
    }
}

/// The target of an assignment.
#[derive(Clone, Debug)]
pub struct Place {
    pub var: u16,
    /// The index of an array element that is only known during the run.
    pub element: Option<Expr>,
    /// Components of the variable, or of the element if `element` exists.
    pub comps: Vec<u16>,
    /// Selects one of several equal parts of `comps`.
    pub part: Option<Expr>,
}

#[derive(Clone, Debug)]
pub enum Stmt {
    /// Starts the life of a variable. Without a value, all components are 0.
    Declare(u16, Option<Expr>),
    Assign(Place, Expr),
    If {
        cond: Expr,
        then: Vec<Stmt>,
        els: Vec<Stmt>,
        writes: Vec<u16>,
    },
    Loop {
        init: Vec<Stmt>,
        cond: Option<Expr>,
        step: Vec<Stmt>,
        body: Vec<Stmt>,
        writes: Vec<u16>,
        span: Span,
    },
    Break,
    Continue,
    Return(Expr),
    Block(Vec<Stmt>),
}

#[derive(Clone, Debug)]
pub struct Function {
    pub name: String,
    pub span: Span,
    pub ret: Ty,
    /// The first variables are the arguments.
    pub args: usize,
    pub vars: Vec<Ty>,
    pub body: Vec<Stmt>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamType {
    Float,
    Int,
    Bool,
    Color,
    Choice,
}

/// A setting of the shader that the user can change.
#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub name: String,
    pub label: String,
    pub kind: ParamType,
    pub unit: Unit,
    pub min: f32,
    pub max: f32,
    /// One value, or the four channels of a color from 0 to 1.
    pub default: [f32; 4],
    pub options: Vec<String>,
    pub span: Span,
}

impl Param {
    pub fn ty(&self) -> Ty {
        match self.kind {
            ParamType::Float => Ty::FLOAT,
            ParamType::Int | ParamType::Choice => Ty::INT,
            ParamType::Bool => Ty::BOOL,
            ParamType::Color => Ty::VEC4,
        }
    }
}

/// What an image returns for a position outside of its area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Edge {
    /// The nearest pixel of the image.
    #[default]
    Clamp,
    /// The image repeats.
    Wrap,
    /// The image repeats, and each second copy is mirrored.
    Mirror,
    Transparent,
}

pub const EDGES: &[(&str, Edge)] = &[("clamp", Edge::Clamp), ("wrap", Edge::Wrap), ("mirror", Edge::Mirror), ("transparent", Edge::Transparent)];

#[derive(Clone, Debug, PartialEq)]
pub struct Texture {
    pub name: String,
    pub label: String,
    pub edge: Edge,
}

#[derive(Clone, Debug)]
pub enum KernelShape {
    Table {
        w: usize,
        h: usize,
        weights: Vec<Expr>,
    },
    /// The weight at each position. A kernel with one axis has one radius.
    Formula {
        radius: Vec<Expr>,
        weight: Expr,
    },
}

#[derive(Clone, Debug)]
pub struct Kernel {
    pub name: String,
    /// The weights are divided by their sum.
    pub normalized: bool,
    pub shape: KernelShape,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Pass {
    pub name: String,
    pub edge: Option<Edge>,
    /// The channels are numbers and not a color, so alpha has no effect on sampling.
    pub data: bool,
    /// The size of the result relative to the input image.
    pub scale: f32,
    pub vars: Vec<Ty>,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Clone, Debug, Default)]
pub struct Program {
    pub params: Vec<Param>,
    pub textures: Vec<Texture>,
    pub edge: Edge,
    pub globals: Vec<Expr>,
    pub kernels: Vec<Kernel>,
    pub functions: Vec<Function>,
    pub passes: Vec<Pass>,
}
