//! Numbers in fields: the text of a value, and the arithmetic that a person can type into a field ("1920/2", "50%").

/// The description of a numeric value: range, step, unit and the mapping to a slider.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Num {
    pub value: f32,
    pub min: f32,
    pub max: f32,
    /// One step of the wheel.
    pub step: f32,
    pub decimals: u8,
    pub unit: &'static str,
    /// Exponent of the slider curve. 1 is linear. 3 gives fine control of small values, for example brush sizes.
    pub curve: f32,
    /// The slider fill starts at zero, and positive values show a plus sign.
    pub signed: bool,
}

impl Num {
    pub const fn new(value: f32, min: f32, max: f32, unit: &'static str) -> Self {
        Self { value, min, max, step: 1.0, decimals: 0, unit, curve: 1.0, signed: min < 0.0 && max > 0.0 }
    }

    pub const fn percent(value: f32) -> Self {
        Self::new(value, 0.0, 100.0, "%")
    }

    pub const fn step(mut self, step: f32, decimals: u8) -> Self {
        self.step = step;
        self.decimals = decimals;
        self
    }

    pub const fn curve(mut self, curve: f32) -> Self {
        self.curve = curve;
        self
    }

    /// The plain number without unit, for the text field.
    pub fn plain(&self) -> String {
        let s = format!("{:.*}", self.decimals as usize, self.value);
        // No "-0" and no zeros at the end of a decimal number.
        let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
        if s == "-0" { "0".into() } else { s }
    }

    pub fn label(&self) -> String {
        let plain = self.plain();
        let digits = plain.trim_start_matches('-');
        let sign = if plain.starts_with('-') {
            "−"
        } else if self.signed && digits != "0" {
            "+"
        } else {
            ""
        };
        let space = if self.unit.is_empty() || matches!(self.unit, "%" | "°") { "" } else { " " };
        format!("{sign}{digits}{space}{}", self.unit)
    }

    /// Rounds to the number of decimals and keeps the value in the range.
    pub fn clean(&self, v: f32) -> f32 {
        if !v.is_finite() {
            return self.value;
        }
        let k = 10f32.powi(self.decimals as i32);
        ((v * k).round() / k).clamp(self.min, self.max)
    }

    /// Position on the slider, 0 to 1.
    pub fn position(&self) -> f32 {
        self.position_of(self.value)
    }

    pub fn position_of(&self, v: f32) -> f32 {
        if self.max <= self.min {
            return 0.0;
        }
        ((v - self.min) / (self.max - self.min)).clamp(0.0, 1.0).powf(1.0 / self.curve)
    }

    pub fn at(&self, position: f32) -> f32 {
        self.clean(self.min + (self.max - self.min) * position.clamp(0.0, 1.0).powf(self.curve))
    }

    pub fn nudged(&self, steps: f32) -> f32 {
        // With a curve, one step is a constant part of the slider, but at least one unit.
        if self.curve != 1.0 {
            let v = self.at(self.position() + steps * 0.02);
            if v != self.value {
                return v;
            }
        }
        self.clean(self.value + steps * self.step)
    }
}

/// Evaluates a number or an expression with `+ - * / ( )`. Units after a number are ignored. A comma is a decimal point.
pub fn parse(text: &str) -> Option<f32> {
    let text: String = text.replace(',', ".").replace('−', "-").replace('×', "*").replace('÷', "/");
    let mut p = Parser { c: text.chars().collect(), i: 0, depth: 0 };
    let v = p.sum()?;
    p.space();
    (p.i == p.c.len() && v.is_finite()).then_some(v as f32)
}

struct Parser {
    c: Vec<char>,
    i: usize,
    depth: u8,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.c.get(self.i).copied()
    }

    fn space(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.i += 1;
        }
    }

    fn eat(&mut self, want: char) -> bool {
        self.space();
        let hit = self.peek() == Some(want);
        self.i += hit as usize;
        hit
    }

    fn sum(&mut self) -> Option<f64> {
        let mut v = self.product()?;
        loop {
            if self.eat('+') {
                v += self.product()?;
            } else if self.eat('-') {
                v -= self.product()?;
            } else {
                return Some(v);
            }
        }
    }

    fn product(&mut self) -> Option<f64> {
        let mut v = self.value()?;
        loop {
            if self.eat('*') {
                v *= self.value()?;
            } else if self.eat('/') {
                v /= self.value()?;
            } else {
                return Some(v);
            }
        }
    }

    fn value(&mut self) -> Option<f64> {
        if self.depth > 32 {
            return None;
        }
        if self.eat('-') {
            self.depth += 1;
            let v = self.value().map(|v| -v);
            self.depth -= 1;
            return v;
        }
        if self.eat('+') {
            self.depth += 1;
            let v = self.value();
            self.depth -= 1;
            return v;
        }
        if self.eat('(') {
            self.depth += 1;
            let v = self.sum()?;
            self.depth -= 1;
            if !self.eat(')') {
                return None;
            }
            self.unit();
            return Some(v);
        }
        self.space();
        let start = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit() || c == '.') {
            self.i += 1;
        }
        let v: f64 = self.c[start..self.i].iter().collect::<String>().parse().ok()?;
        self.unit();
        Some(v)
    }

    fn unit(&mut self) {
        self.space();
        while self.peek().is_some_and(|c| c.is_alphabetic() || c == '%' || c == '°') {
            self.i += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_show_sign_unit_and_no_useless_zeros() {
        assert_eq!(Num::new(14.0, 1.0, 5000.0, "px").label(), "14 px");
        assert_eq!(Num::percent(92.0).label(), "92%");
        assert_eq!(Num::new(22.0, -100.0, 100.0, "").label(), "+22");
        assert_eq!(Num::new(-7.0, -100.0, 100.0, "").label(), "−7");
        assert_eq!(Num::new(0.0, -100.0, 100.0, "").label(), "0");
        assert_eq!(Num::new(-0.001, -5.0, 5.0, "").step(0.1, 2).label(), "0");
        assert_eq!(Num::new(1.5, 0.0, 10.0, "").step(0.1, 2).label(), "1.5");
        assert_eq!(Num::new(100.0, 0.0, 200.0, "").label(), "100");
    }

    #[test]
    fn the_slider_position_and_the_value_agree() {
        for n in [Num::percent(40.0), Num::new(30.0, 1.0, 5000.0, "px").curve(3.0), Num::new(-20.0, -100.0, 100.0, "")] {
            assert!((n.at(n.position()) - n.value).abs() <= 0.5, "{n:?}");
            assert_eq!(n.at(0.0), n.min);
            assert_eq!(n.at(1.0), n.max);
        }
        let brush = Num::new(3.0, 1.0, 5000.0, "px").curve(3.0);
        assert!(brush.nudged(1.0) > 3.0 && brush.nudged(-1.0) < 3.0);
        assert_eq!(Num::percent(100.0).nudged(1.0), 100.0);
    }

    #[test]
    fn a_field_accepts_arithmetic_and_units() {
        for (text, want) in [
            ("12", 12.0),
            (" 12,5 px", 12.5),
            ("1920/2", 960.0),
            ("50%", 50.0),
            ("-(2+3)*4", -20.0),
            ("−4", -4.0),
            ("10 - 4 - 3", 3.0),
            ("2 * (3 + 4) px", 14.0),
            (".5", 0.5),
        ] {
            assert_eq!(parse(text), Some(want), "{text}");
        }
        for bad in ["", "abc", "1/0", "1+", "(2", "2)", "1 2", "--", "1..2", &"(".repeat(500), &"-".repeat(500)] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
