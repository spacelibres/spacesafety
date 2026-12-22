//! Presentation bands for reported collision probabilities. No maneuver decisions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Band {
    High,
    Medium,
    Low,
    Unknown,
}
impl Band {
    pub const fn key(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
            Self::Unknown => "unknown",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thresholds {
    high: f64,
    medium: f64,
}
impl Default for Thresholds {
    fn default() -> Self {
        Self {
            high: 1e-4,
            medium: 1e-5,
        }
    }
}
impl Thresholds {
    pub fn new(high: f64, medium: f64) -> crate::Result<Self> {
        if !(0. < medium && medium < high && high <= 1.) {
            return Err("expected 0 < medium < high <= 1".into());
        }
        Ok(Self { high, medium })
    }
    pub const fn high(self) -> f64 {
        self.high
    }
    pub const fn medium(self) -> f64 {
        self.medium
    }
    pub fn classify(self, pc: Option<f64>) -> Band {
        match pc.filter(|v| (0.0..=1.0).contains(v)) {
            None => Band::Unknown,
            Some(v) if v >= self.high => Band::High,
            Some(v) if v >= self.medium => Band::Medium,
            Some(_) => Band::Low,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inclusive_boundaries_and_missing_values() {
        for t in [Thresholds::default(), Thresholds::new(0.1, 0.01).unwrap()] {
            for (v, band) in [
                (0., Band::Low),
                (t.medium(), Band::Medium),
                (t.high(), Band::High),
                (1., Band::High),
                (-1., Band::Unknown),
                (f64::NAN, Band::Unknown),
                (1.1, Band::Unknown),
            ] {
                assert_eq!(t.classify(Some(v)), band);
            }
            assert_eq!(t.classify(None), Band::Unknown)
        }
        assert!(Thresholds::new(0.01, 0.1).is_err());
    }
}
