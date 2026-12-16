use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decimal {
    pub mantissa: i128,
    pub scale: u8,
}

fn pow10(exp: u8) -> i128 {
    10i128.pow(exp as u32)
}

impl Decimal {
    pub fn new(mantissa: i128, scale: u8) -> Self {
        Self { mantissa, scale }
    }

    pub fn from_i64(v: i64) -> Self {
        Self {
            mantissa: v as i128,
            scale: 0,
        }
    }

    pub fn parse(input: &str) -> Option<Self> {
        let s = input.trim();
        if s.is_empty() {
            return None;
        }
        let (neg, rest) = if let Some(stripped) = s.strip_prefix('-') {
            (true, stripped)
        } else if let Some(stripped) = s.strip_prefix('+') {
            (false, stripped)
        } else {
            (false, s)
        };
        let parts: Vec<&str> = rest.split('.').collect();
        if parts.len() > 2 || parts[0].is_empty() && (parts.len() == 1 || parts[1].is_empty()) {
            return None;
        }
        let int_part = parts[0];
        let frac_part = if parts.len() == 2 { parts[1] } else { "" };
        if !int_part.bytes().all(|b| b.is_ascii_digit())
            || !frac_part.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let scale = frac_part.len();
        if scale > 18 {
            return None;
        }
        let mut combined = String::with_capacity(int_part.len() + frac_part.len());
        combined.push_str(int_part);
        combined.push_str(frac_part);
        let mag = combined.parse::<i128>().ok()?;
        let mantissa = if neg { -mag } else { mag };
        Some(Self {
            mantissa,
            scale: scale as u8,
        })
    }

    pub fn rescale(&self, target: u8) -> Self {
        if self.scale == target {
            *self
        } else if target > self.scale {
            Self {
                mantissa: self.mantissa * pow10(target - self.scale),
                scale: target,
            }
        } else {
            let factor = pow10(self.scale - target);
            Self {
                mantissa: self.mantissa / factor,
                scale: target,
            }
        }
    }

    pub fn add(&self, other: &Self) -> Self {
        let s = self.scale.max(other.scale);
        let a = self.rescale(s);
        let b = other.rescale(s);
        Self {
            mantissa: a.mantissa + b.mantissa,
            scale: s,
        }
    }

    pub fn sub(&self, other: &Self) -> Self {
        let s = self.scale.max(other.scale);
        let a = self.rescale(s);
        let b = other.rescale(s);
        Self {
            mantissa: a.mantissa - b.mantissa,
            scale: s,
        }
    }

    pub fn mul(&self, other: &Self) -> Self {
        Self {
            mantissa: self.mantissa * other.mantissa,
            scale: self.scale.saturating_add(other.scale),
        }
    }

    pub fn div_scaled(&self, other: &Self, out_scale: u8) -> Option<Self> {
        if other.mantissa == 0 {
            return None;
        }
        let shift = (out_scale as i32) + (other.scale as i32) - (self.scale as i32);
        let num = if shift >= 0 {
            self.mantissa * pow10(shift as u8)
        } else {
            self.mantissa / pow10((-shift) as u8)
        };
        Some(Self {
            mantissa: num / other.mantissa,
            scale: out_scale,
        })
    }

    pub fn abs(&self) -> Self {
        Self {
            mantissa: self.mantissa.abs(),
            scale: self.scale,
        }
    }

    pub fn render(&self) -> String {
        if self.scale == 0 {
            return self.mantissa.to_string();
        }
        let neg = self.mantissa < 0;
        let mag = self.mantissa.abs();
        let factor = pow10(self.scale);
        let int_p = mag / factor;
        let frac_p = mag % factor;
        let sign = if neg { "-" } else { "" };
        format!(
            "{}{}.{:0width$}",
            sign,
            int_p,
            frac_p,
            width = self.scale as usize
        )
    }
}

impl PartialOrd for Decimal {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Decimal {
    fn cmp(&self, other: &Self) -> Ordering {
        let s = self.scale.max(other.scale);
        self.rescale(s).mantissa.cmp(&other.rescale(s).mantissa)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SqlType {
    Int,
    Decimal(u8),
    Text,
    Bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SqlValue {
    Null,
    Int(i64),
    Decimal(Decimal),
    Text(String),
    Bool(bool),
}

impl SqlValue {
    pub fn display(&self) -> String {
        match self {
            SqlValue::Null => "NULL".to_string(),
            SqlValue::Int(i) => i.to_string(),
            SqlValue::Decimal(d) => d.render(),
            SqlValue::Text(s) => s.clone(),
            SqlValue::Bool(b) => b.to_string(),
        }
    }

    pub fn as_decimal(&self) -> Option<Decimal> {
        match self {
            SqlValue::Decimal(d) => Some(*d),
            SqlValue::Int(i) => Some(Decimal::from_i64(*i)),
            _ => None,
        }
    }

    pub fn matches_type(&self, ty: SqlType) -> bool {
        match (self, ty) {
            (SqlValue::Null, _) => true,
            (SqlValue::Int(_), SqlType::Int) => true,
            (SqlValue::Int(_), SqlType::Decimal(_)) => true,
            (SqlValue::Decimal(_), SqlType::Decimal(_)) => true,
            (SqlValue::Text(_), SqlType::Text) => true,
            (SqlValue::Bool(_), SqlType::Bool) => true,
            _ => false,
        }
    }

    pub fn coerce(self, ty: SqlType) -> Option<SqlValue> {
        match (self, ty) {
            (SqlValue::Null, _) => Some(SqlValue::Null),
            (SqlValue::Int(i), SqlType::Int) => Some(SqlValue::Int(i)),
            (SqlValue::Int(i), SqlType::Decimal(s)) => Some(SqlValue::Decimal(Decimal::from_i64(i).rescale(s))),
            (SqlValue::Decimal(d), SqlType::Decimal(s)) => Some(SqlValue::Decimal(d.rescale(s))),
            (SqlValue::Text(t), SqlType::Text) => Some(SqlValue::Text(t)),
            (SqlValue::Bool(b), SqlType::Bool) => Some(SqlValue::Bool(b)),
            _ => None,
        }
    }

    pub fn cmp_sql(&self, other: &SqlValue) -> Ordering {
        match (self, other) {
            (SqlValue::Null, SqlValue::Null) => Ordering::Equal,
            (SqlValue::Null, _) => Ordering::Less,
            (_, SqlValue::Null) => Ordering::Greater,
            (SqlValue::Int(a), SqlValue::Int(b)) => a.cmp(b),
            (SqlValue::Decimal(a), SqlValue::Decimal(b)) => a.cmp(b),
            (SqlValue::Int(a), SqlValue::Decimal(b)) => Decimal::from_i64(*a).cmp(b),
            (SqlValue::Decimal(a), SqlValue::Int(b)) => a.cmp(&Decimal::from_i64(*b)),
            (SqlValue::Text(a), SqlValue::Text(b)) => a.cmp(b),
            (SqlValue::Bool(a), SqlValue::Bool(b)) => a.cmp(b),
            _ => self.display().cmp(&other.display()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_decimal_avoids_binary_floating_point_error() {
        let a = Decimal::parse("0.10").unwrap();
        let b = Decimal::parse("0.20").unwrap();
        let sum = a.add(&b);
        assert_eq!(sum.render(), "0.30");
        assert_eq!(sum, Decimal::parse("0.30").unwrap());

        let price = Decimal::parse("19.95").unwrap();
        let tax_rate = Decimal::parse("0.16").unwrap();
        let tax = price.mul(&tax_rate);
        assert_eq!(tax.render(), "3.1920");
        assert_eq!(tax.rescale(2).render(), "3.19");

        let ratio = Decimal::parse("10.00")
            .unwrap()
            .div_scaled(&Decimal::parse("4").unwrap(), 2)
            .unwrap();
        assert_eq!(ratio.render(), "2.50");
    }
}
