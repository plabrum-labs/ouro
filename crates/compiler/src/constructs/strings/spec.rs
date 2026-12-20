use crate::driver::span::Span;
use crate::pipeline::tree::{v, Kind, Node};

/// The alignment part of a format spec.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
}

/// A format spec `[<|>][0][width][,][.Nf]` after the `:` of an f-string
/// placeholder, already checked against that grammar by the lexer.
#[derive(Clone, Debug, PartialEq)]
pub struct FormatSpec {
    pub align: Option<Align>,
    /// `0`: pad with zeros after the sign. Only with a width, and never with
    /// an alignment or `,`.
    pub zero: bool,
    pub width: Option<i64>,
    /// `,`: a comma every three digits.
    pub grouping: bool,
    /// `.Nf`: digits after the decimal point (`float` only, `0..=100`).
    pub precision: Option<u32>,
    /// The spec text, from after the `:` to before the `}`.
    pub span: Span,
}

impl FormatSpec {
    /// The spec as the parser stores it: `align;zero;width;grouping;precision`.
    pub fn node(&self) -> Node {
        let align = match self.align {
            Some(Align::Left) => "<",
            Some(Align::Right) => ">",
            None => "",
        };
        let text = format!(
            "{align};{};{};{};{}",
            u8::from(self.zero),
            self.width.map_or(String::new(), |w| w.to_string()),
            u8::from(self.grouping),
            self.precision.map_or(String::new(), |p| p.to_string())
        );
        Node::leaf(Kind::Spec, &text, self.span)
    }

    pub fn of(n: v::Spec) -> Option<FormatSpec> {
        let parts: Vec<&str> = n.text().split(';').collect();
        let [align, zero, width, grouping, precision] = parts[..] else {
            return None;
        };
        Some(FormatSpec {
            align: match align {
                "<" => Some(Align::Left),
                ">" => Some(Align::Right),
                _ => None,
            },
            zero: zero == "1",
            width: width.parse().ok(),
            grouping: grouping == "1",
            precision: precision.parse().ok(),
            span: n.span(),
        })
    }
}
