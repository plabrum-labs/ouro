//! The functions `math.ouro` declares with `extern def`.

pub fn float_exp(x: f64) -> f64 {
    x.exp()
}

/// The natural logarithm, for `x > 0`.
pub fn float_ln(x: f64) -> f64 {
    x.ln()
}
