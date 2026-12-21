//! src/helpers/mathex.ts

pub fn is_base_decimal(value: f64) -> bool {
    if value < 0.0 {
        return false;
    }
    if value > 1e18 {
        return true;
    }
    let mut current = value;
    while current > 1.0 {
        if current % 10.0 != 0.0 {
            return false;
        }
        current /= 10.0;
    }
    true
}

pub fn greater_or_equal(x1: f64, x2: f64, epsilon: f64) -> bool {
    (x2 - x1) <= epsilon
}

pub fn equal(x1: f64, x2: f64, epsilon: f64) -> bool {
    (x1 - x2).abs() < epsilon
}

pub fn clamp(value: f64, min_val: f64, max_val: f64) -> f64 {
    value.max(min_val).min(max_val)
}

pub fn ceiled_even(x: f64) -> f64 {
    let c = x.ceil();
    if c % 2.0 != 0.0 {
        c - 1.0
    } else {
        c
    }
}

pub fn ceiled_odd(x: f64) -> f64 {
    let c = x.ceil();
    if c % 2.0 == 0.0 {
        c - 1.0
    } else {
        c
    }
}
