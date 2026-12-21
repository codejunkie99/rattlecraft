//! Variables, data sets and the files that hold them.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VarKind {
    Visibility,
    Text,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Variable {
    pub name: String,
    pub layer: u32,
    pub kind: VarKind,
}
