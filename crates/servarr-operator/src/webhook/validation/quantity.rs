//! The Kubernetes resource quantity grammar, for the bounds checks of admission.
//!
//! `kube_quantity` 0.9.0 does not fit: it reads numbers as floating point, rejects `1Ei`, and
//! orders `1024` and `1Ki` wrongly.

/// An exact amount in billionths of one unit, which is the smallest step Kubernetes holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Amount(u128);

/// The API server holds an amount in a signed 64-bit integer.
const LARGEST: u128 = i64::MAX as u128 * 1_000_000_000;

const TOO_LARGE: &str = "is too large";
const MALFORMED: &str = "is not a Kubernetes quantity";
const TOO_MANY_DIGITS: &str = "has too many digits";

/// Read one resource quantity, such as `500m`, `1.5Gi` or `1e3`.
///
/// # Errors
///
/// Returns why the text cannot be a CPU or memory amount.
pub(super) fn parse_quantity(text: &str) -> Result<Amount, &'static str> {
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let split = unsigned
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(unsigned.len());
    let (number, suffix) = unsigned.split_at_checked(split).ok_or(MALFORMED)?;
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    if (whole.is_empty() && fraction.is_empty()) || fraction.contains('.') {
        return Err(MALFORMED);
    }
    let (binary, exponent) = multiplier(suffix).ok_or(MALFORMED)?;
    let fraction = fraction.trim_end_matches('0');
    let mut mantissa: u128 = 0;
    for digit in whole.bytes().chain(fraction.bytes()) {
        mantissa = mantissa
            .checked_mul(10)
            .and_then(|m| m.checked_add(u128::from(digit.saturating_sub(b'0'))))
            .ok_or(TOO_MANY_DIGITS)?;
    }
    // As Kubernetes does, accept `-0`.
    if text.starts_with('-') && mantissa != 0 {
        return Err("must not be negative");
    }
    // Nine more powers of ten turn units into billionths.
    let places = i32::try_from(fraction.len()).map_err(|_| TOO_LARGE)?;
    let power = exponent.saturating_add(9).saturating_sub(places);
    scale(mantissa.checked_mul(binary).ok_or(TOO_MANY_DIGITS)?, power)
}

/// Apply a power of ten. A part below one billionth rounds up, as Kubernetes does.
fn scale(value: u128, power: i32) -> Result<Amount, &'static str> {
    if value == 0 {
        return Ok(Amount(0));
    }
    let factor = 10u128.checked_pow(power.unsigned_abs());
    let scaled = if power >= 0 {
        factor.and_then(|f| value.checked_mul(f)).ok_or(TOO_LARGE)?
    } else {
        factor.map_or(1, |f| value.div_ceil(f))
    };
    if scaled > LARGEST {
        return Err(TOO_LARGE);
    }
    Ok(Amount(scaled))
}

/// The binary multiplier and the power of ten of a suffix.
fn multiplier(suffix: &str) -> Option<(u128, i32)> {
    let decimal = |exponent| Some((1, exponent));
    let binary = |shift: u32| Some((1u128 << shift, 0));
    match suffix {
        "" => decimal(0),
        "n" => decimal(-9),
        "u" => decimal(-6),
        "m" => decimal(-3),
        "k" => decimal(3),
        "M" => decimal(6),
        "G" => decimal(9),
        "T" => decimal(12),
        "P" => decimal(15),
        "E" => decimal(18),
        "Ki" => binary(10),
        "Mi" => binary(20),
        "Gi" => binary(30),
        "Ti" => binary(40),
        "Pi" => binary(50),
        "Ei" => binary(60),
        _ => {
            let exponent = suffix.strip_prefix(['e', 'E'])?;
            decimal(exponent.parse().ok()?)
        }
    }
}
