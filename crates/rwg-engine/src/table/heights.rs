//! Sparse Fenwick index: estimated heights need no per-record allocation.

use std::collections::{BTreeMap, HashMap};

pub(super) struct Heights {
    pub count: u64,
    estimate: f64,
    measured: BTreeMap<u64, f64>,
    tree: HashMap<u64, f64>,
}

impl Heights {
    pub fn invalidate(&mut self) {
        self.measured.clear();
        self.tree.clear();
    }
    pub fn new(estimate: f64) -> Self {
        Self {
            count: 0,
            estimate: estimate.max(1.0),
            measured: BTreeMap::new(),
            tree: HashMap::new(),
        }
    }
    pub fn resize(&mut self, count: u64) {
        if self.count == count {
            return;
        }
        self.count = count;
        self.measured.retain(|&position, _| position < count);
        self.tree.clear();
        for (position, height) in self.measured.clone() {
            self.add(position, height - self.estimate);
        }
    }
    fn add(&mut self, position: u64, delta: f64) {
        let mut index = position + 1;
        while index <= self.count {
            let total = self.tree.get(&index).copied().unwrap_or(0.0) + delta;
            if total.abs() < 0.00001 {
                self.tree.remove(&index);
            } else {
                self.tree.insert(index, total);
            }
            let Some(next) = index.checked_add(index.isolate_lowest_one()) else {
                break;
            };
            index = next;
        }
    }
    pub fn measure(&mut self, position: u64, height: f64) -> bool {
        if position >= self.count || !height.is_finite() || height < 0.0 {
            return false;
        }
        let old = self
            .measured
            .get(&position)
            .copied()
            .unwrap_or(self.estimate);
        if (old - height).abs() < 0.01 {
            return false;
        }
        self.measured.insert(position, height);
        self.add(position, height - old);
        true
    }
    const GAP_LIMIT: f64 = 4_000_000.0;

    fn compressed(&self) -> bool {
        self.count as f64 * self.estimate >= Self::GAP_LIMIT
            || self.prefix(self.count) >= Self::GAP_LIMIT
    }

    // A compressed gap uses a stable pitch. Measuring a mounted row or
    // evicting an old measurement cannot move a distant gap boundary.
    pub fn gap_prefix(&self, position: u64) -> f64 {
        if self.compressed() {
            position as f64 * Self::GAP_LIMIT / self.count as f64
        } else {
            self.prefix(position)
        }
    }

    pub fn gap_seek(&self, offset: f64) -> u64 {
        if self.compressed() {
            ((offset * self.count as f64 / Self::GAP_LIMIT) as u64).min(self.count - 1)
        } else {
            self.seek(offset)
        }
    }
    pub fn prefix(&self, count: u64) -> f64 {
        let mut i = count.min(self.count);
        let mut total = i as f64 * self.estimate;
        while i != 0 {
            total += self.tree.get(&i).copied().unwrap_or(0.0);
            i &= i - 1;
        }
        total
    }
    pub fn seek(&self, offset: f64) -> u64 {
        if self.count == 0 {
            return 0;
        }
        let mut step = 1u64 << (63 - self.count.leading_zeros());
        let mut position = 0u64;
        let mut sum = 0.0;
        while step > 0 {
            if let Some(next) = position.checked_add(step).filter(|&n| n <= self.count) {
                let part = next.isolate_lowest_one() as f64 * self.estimate
                    + self.tree.get(&next).copied().unwrap_or(0.0);
                if sum + part <= offset {
                    position = next;
                    sum += part;
                }
            }
            step >>= 1;
        }
        position.min(self.count - 1)
    }
    pub fn retain_near(&mut self, position: u64) {
        while self.measured.len() > 8192 {
            let first = *self.measured.first_key_value().unwrap().0;
            let last = *self.measured.last_key_value().unwrap().0;
            let remove = if position.abs_diff(first) > position.abs_diff(last) {
                first
            } else {
                last
            };
            let height = self.measured.remove(&remove).unwrap();
            self.add(remove, self.estimate - height);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sparse_prefix_and_seek_match_a_dense_oracle_through_updates() {
        let mut index = Heights::new(20.0);
        index.resize(1000);
        let mut values = vec![20.0; 1000];
        for n in (0..1000).step_by(7) {
            values[n] = (n % 41 + 1) as f64;
            index.measure(n as u64, values[n]);
        }
        let mut sum = 0.0;
        for (n, &height) in values.iter().enumerate() {
            assert!((index.prefix(n as u64) - sum).abs() < 0.001);
            assert_eq!(index.seek(sum + height / 2.0), n as u64);
            sum += height;
        }
        index.resize(100_000_000);
        assert_eq!(index.seek(index.prefix(99_999_999) + 10.0), 99_999_999);
        assert!(index.tree.len() < 4000);
    }
}
