#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Size2D {
    pub width: f32,
    pub height: f32,
}

impl Size2D {
    pub const ZERO: Self = Self {
        width: 0.0,
        height: 0.0,
    };

    pub const fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }

    pub fn is_empty(self) -> bool {
        self.width <= 0.0 || self.height <= 0.0
    }

    pub fn is_finite(self) -> bool {
        self.width.is_finite() && self.height.is_finite()
    }
}

impl std::ops::Mul<f32> for Size2D {
    type Output = Self;

    fn mul(self, rhs: f32) -> Self::Output {
        Self::new(self.width * rhs, self.height * rhs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_size_detects_non_positive_extent() {
        assert!(Size2D::ZERO.is_empty());
        assert!(Size2D::new(10.0, 0.0).is_empty());
        assert!(!Size2D::new(10.0, 20.0).is_empty());
    }

    #[test]
    fn size_scales_by_factor() {
        assert_eq!(Size2D::new(10.0, 20.0) * 0.5, Size2D::new(5.0, 10.0));
    }
}
