//! Keyed placement uses a longest increasing subsequence of old positions.
//! JS retains constructors/inputs; Rust plans native moves over opaque IDs.

use std::collections::HashMap;

pub(crate) fn moves(current: &[u64], desired: &[u64]) -> Vec<(u64, u64)> {
    let positions: HashMap<_, _> = current.iter().enumerate().map(|(i, &id)| (id, i)).collect();
    let mut tails = Vec::new();
    let mut ends = Vec::new();
    let mut previous = vec![usize::MAX; desired.len()];
    for (i, id) in desired.iter().enumerate() {
        let Some(&position) = positions.get(id) else {
            continue;
        };
        let slot = tails.partition_point(|&p| p < position);
        if slot > 0 {
            previous[i] = ends[slot - 1];
        }
        if slot == tails.len() {
            tails.push(position);
            ends.push(i);
        } else {
            tails[slot] = position;
            ends[slot] = i;
        }
    }
    let mut keep = vec![false; desired.len()];
    let mut at = ends.last().copied().unwrap_or(usize::MAX);
    while at != usize::MAX {
        keep[at] = true;
        at = previous[at];
    }
    let mut moves = Vec::with_capacity(desired.len() - tails.len());
    let mut reference = 0;
    for (i, &id) in desired.iter().enumerate().rev() {
        if !keep[i] {
            moves.push((id, reference));
        }
        reference = id;
    }
    moves
}

#[cfg(test)]
mod tests {
    use super::*;

    fn permutations(xs: &mut [u64], at: usize, out: &mut Vec<Vec<u64>>) {
        if at == xs.len() {
            out.push(xs.to_vec());
            return;
        }
        for i in at..xs.len() {
            xs.swap(at, i);
            permutations(xs, at + 1, out);
            xs.swap(at, i);
        }
    }

    #[test]
    fn all_four_host_permutations_are_correct_and_minimal() {
        let mut cases = Vec::new();
        permutations(&mut [1, 2, 3, 4], 0, &mut cases);
        for current in &cases {
            for desired in &cases {
                // Independent exhaustive common-subsequence oracle, not LIS.
                let longest = (0u32..16)
                    .filter_map(|mask| {
                        let subset: Vec<_> = current
                            .iter()
                            .enumerate()
                            .filter(|(i, _)| mask & (1 << i) != 0)
                            .map(|(_, id)| id)
                            .collect();
                        let mut rest = desired.iter();
                        subset
                            .iter()
                            .all(|id| rest.any(|x| x == *id))
                            .then_some(subset.len())
                    })
                    .max()
                    .unwrap();
                let plan = moves(current, desired);
                assert_eq!(plan.len(), 4 - longest, "{current:?} -> {desired:?}");
                let mut actual = current.clone();
                for (id, reference) in plan {
                    actual.retain(|&x| x != id);
                    let at = actual
                        .iter()
                        .position(|&x| x == reference)
                        .unwrap_or(actual.len());
                    actual.insert(at, id);
                }
                assert_eq!(&actual, desired);
            }
        }
        assert_eq!(moves(&[1, 3], &[9, 1, 3, 8]).len(), 2);
    }
}
