//! Disks to choose from.

/// A mounted local disk.
#[derive(Debug, Clone)]
pub struct Drive {
    /// Root path.
    pub root: String,
    pub label: String,
    pub filesystem: String,
    pub total: u64,
    pub free: u64,
}

impl Drive {
    pub fn used_ratio(&self) -> f64 {
        if self.total == 0 {
            return 0.0;
        }
        self.total.saturating_sub(self.free) as f64 / self.total as f64
    }
}
