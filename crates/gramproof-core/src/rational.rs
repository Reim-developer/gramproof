//! Exact rational arithmetic for JSON numbers.
//!
//! JSON numbers are finite decimals. Bounds and witness values are
//! handled as exact rationals so that comparisons never depend on
//! binary floating point rounding.

use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, Signed, ToPrimitive, Zero};

/// Parses a JSON number literal into an exact rational.
///
/// The input must follow the JSON number grammar:
/// `-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?`.
#[must_use]
pub fn parse_json_number(text: &str) -> Option<BigRational> {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    let negative = if bytes.first() == Some(&b'-') {
        i = 1;
        true
    } else {
        false
    };
    let int_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == int_start {
        return None;
    }
    let int_part = &text[int_start..i];
    let frac_part = if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        let frac_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == frac_start {
            return None;
        }
        &text[frac_start..i]
    } else {
        ""
    };
    let exponent: i64 =
        if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
            i += 1;
            let exp_start = i;
            if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
                i += 1;
            }
            let digits_start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i == digits_start {
                return None;
            }
            text[exp_start..i].parse().ok()?
        } else {
            0
        };
    if i != bytes.len() {
        return None;
    }
    let mut mantissa_digits = String::from(int_part);
    mantissa_digits.push_str(frac_part);
    let mantissa: BigInt = mantissa_digits.parse().ok()?;
    let scale = exponent - i64::try_from(frac_part.len()).ok()?;
    let ten = BigInt::from(10);
    let value = if scale >= 0 {
        BigRational::from_integer(
            mantissa * ten.pow(u32::try_from(scale).ok()?),
        )
    } else {
        BigRational::new(mantissa, ten.pow(u32::try_from(-scale).ok()?))
    };
    Some(if negative { -value } else { value })
}

/// Serializes a rational as a JSON number literal.
///
/// Returns `None` when the rational has no finite decimal expansion
/// (its reduced denominator has prime factors other than 2 and 5).
/// The output is canonical: no leading `+`, no trailing zeros in the
/// fraction, no exponent notation.
#[must_use]
pub fn to_decimal_string(value: &BigRational) -> Option<String> {
    if value.is_zero() {
        return Some("0".to_owned());
    }
    let sign = if value.is_negative() { "-" } else { "" };
    let abs = value.abs();
    let numer = abs.numer().clone();
    let denom = abs.denom().clone();
    // Factor the denominator into 2^a * 5^b * rest.
    let two = BigInt::from(2);
    let five = BigInt::from(5);
    let mut rest = denom;
    let mut a = 0u32;
    while (&rest % &two).is_zero() {
        rest /= &two;
        a += 1;
    }
    let mut b = 0u32;
    while (&rest % &five).is_zero() {
        rest /= &five;
        b += 1;
    }
    if !rest.is_one() {
        return None;
    }
    let places = a.max(b);
    let scaled = numer * two.pow(places - a) * five.pow(places - b);
    let digits = scaled.to_string();
    if places == 0 {
        return Some(format!("{sign}{digits}"));
    }
    let places_usize = usize::try_from(places).ok()?;
    let padded = if digits.len() <= places_usize {
        format!("{:0>width$}", digits, width = places_usize + 1)
    } else {
        digits
    };
    let split = padded.len() - places_usize;
    let int_part = &padded[..split];
    let frac_part = padded[split..].trim_end_matches('0');
    if frac_part.is_empty() {
        Some(format!("{sign}{int_part}"))
    } else {
        Some(format!("{sign}{int_part}.{frac_part}"))
    }
}

/// Returns true when the rational is an integer.
#[must_use]
pub fn is_integer(value: &BigRational) -> bool {
    value.denom().is_one()
}

/// Smallest integer greater than or equal to the rational.
#[must_use]
pub fn ceil(value: &BigRational) -> BigInt {
    let numer = value.numer();
    let denom = value.denom();
    if numer.is_negative() {
        numer / denom
    } else {
        (numer + denom - BigInt::one()) / denom
    }
}

/// Largest integer less than or equal to the rational.
#[must_use]
pub fn floor(value: &BigRational) -> BigInt {
    let numer = value.numer();
    let denom = value.denom();
    if numer.is_negative() {
        (numer - denom + BigInt::one()) / denom
    } else {
        numer / denom
    }
}

/// Counts the significant decimal digits of a finite decimal.
///
/// Zero has one significant digit. Returns `None` for rationals
/// without a finite decimal expansion.
#[must_use]
pub fn significant_digits(value: &BigRational) -> Option<u32> {
    let text = to_decimal_string(value)?;
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    let trimmed = digits.trim_start_matches('0');
    let trimmed = trimmed.trim_end_matches('0');
    if trimmed.is_empty() {
        return Some(1);
    }
    u32::try_from(trimmed.len()).ok()
}

/// Converts a small integer into a rational.
#[must_use]
pub fn from_i64(value: i64) -> BigRational {
    BigRational::from_integer(BigInt::from(value))
}

/// Converts a rational to `i64` when it is an integer in range.
#[must_use]
pub fn to_i64(value: &BigRational) -> Option<i64> {
    if is_integer(value) {
        value.numer().to_i64()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_serializes() {
        for (text, canonical) in [
            ("0", "0"),
            ("-0", "0"),
            ("42", "42"),
            ("-17", "-17"),
            ("1.50", "1.5"),
            ("0.001", "0.001"),
            ("1e3", "1000"),
            ("1.2e-3", "0.0012"),
            (
                "123456789012345678901234567890",
                "123456789012345678901234567890",
            ),
        ] {
            let value = parse_json_number(text).expect("parse");
            assert_eq!(
                to_decimal_string(&value).as_deref(),
                Some(canonical),
                "input {text}"
            );
        }
    }

    #[test]
    fn rejects_malformed() {
        for text in ["", "-", "1.", ".5", "01x", "1e", "1e+", "+1"] {
            assert!(parse_json_number(text).is_none(), "input {text}");
        }
    }

    #[test]
    fn non_terminating_has_no_decimal() {
        let third = BigRational::new(BigInt::one(), BigInt::from(3));
        assert!(to_decimal_string(&third).is_none());
        assert!(significant_digits(&third).is_none());
    }

    #[test]
    fn ceil_floor() {
        let v = parse_json_number("-1.5").expect("parse");
        assert_eq!(ceil(&v), BigInt::from(-1));
        assert_eq!(floor(&v), BigInt::from(-2));
        let w = parse_json_number("2.0").expect("parse");
        assert_eq!(ceil(&w), BigInt::from(2));
        assert_eq!(floor(&w), BigInt::from(2));
    }

    #[test]
    fn significant_digit_counts() {
        for (text, digits) in
            [("0", 1), ("1000", 1), ("1230", 3), ("0.0012", 2)]
        {
            let value = parse_json_number(text).expect("parse");
            assert_eq!(significant_digits(&value), Some(digits));
        }
    }
}
