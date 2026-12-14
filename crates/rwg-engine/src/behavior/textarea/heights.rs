//! Dense Fenwick sums of logical line heights. A hidden line contributes
//! zero. Accumulate in f64 so a short scroll far down a file keeps precision.

#[derive(Default)]
pub(super) struct Heights(Vec<f64>);

impl Heights {
    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn build(&mut self, values: impl Iterator<Item = f32>) {
        self.0.clear();
        self.0.extend(values.map(f64::from));
        for i in 0..self.0.len() {
            let parent = i | (i + 1);
            if parent < self.0.len() {
                self.0[parent] += self.0[i];
            }
        }
    }

    pub fn prefix(&self, count: usize) -> f64 {
        let mut i = count.min(self.0.len());
        let mut sum = 0.0;
        while i != 0 {
            sum += self.0[i - 1];
            i &= i - 1;
        }
        sum
    }

    pub fn set(&mut self, mut i: usize, height: f32) {
        if i >= self.0.len() {
            return;
        }
        let delta = f64::from(height) - (self.prefix(i + 1) - self.prefix(i));
        if delta != 0.0 {
            while i < self.0.len() {
                self.0[i] += delta;
                i |= i + 1;
            }
        }
    }

    /// The line containing y and the offset within it. Keep the final
    /// non-empty line as the anchor even when a wheel step overshoots.
    pub fn locate(&self, y: f64) -> (usize, f32) {
        if self.is_empty() {
            return (0, 0.0);
        }
        let y = y.max(0.0);
        let target = y.min(self.prefix(self.0.len()).next_down());
        let mut step = 1 << self.0.len().ilog2();
        let mut i = 0;
        let mut before = 0.0;
        while step > 0 {
            let next = i + step;
            if next <= self.0.len() && before + self.0[next - 1] <= target {
                before += self.0[next - 1];
                i = next;
            }
            step >>= 1;
        }
        (i, (y - before) as f32)
    }
}

#[test]
fn prefix_and_seek_handle_folds_and_remeasurement() {
    let mut index = Heights::default();
    index.build([10., 0., 0., 20., 0.].into_iter());
    assert_eq!(index.locate(10.), (3, 0.));
    assert_eq!(index.locate(50.), (3, 40.));
    index.set(0, 17.);
    assert_eq!(index.prefix(5), 37.);
    assert_eq!(index.locate(19.), (3, 2.));
    assert_eq!(index.locate(-10.), (0, 0.));
}
