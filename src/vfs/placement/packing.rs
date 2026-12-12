//! Deterministic best fit, largest payload first. A selected tree is indivisible.
//! Shared APFS containers consume one free-space budget even when two mounted
//! volumes or several chosen folders point into it.
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug)]
pub(super) struct Space {
    pub pool: [u8; 32],
    pub available: u64,
    pub unit: u64,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Size {
    pub bytes: u64,
    pub entries: u64,
}

impl Size {
    pub(super) fn estimate(self, unit: u64) -> Option<u64> {
        // One allocation block per object covers rounding and directories.
        // Never credit the old destination during replacement.
        if unit == 0 || self.entries == 0 {
            return None;
        }
        self.bytes
            .div_ceil(unit)
            .checked_add(self.entries)?
            .checked_mul(unit)
    }
}

pub(super) fn reserve(unit: u64) -> Option<u64> {
    unit.checked_mul(16)
}

pub(super) struct Layout {
    pub owner: Vec<Option<usize>>,
    pub planned: Vec<u64>,
    pub free: Vec<u64>,
}

pub(super) fn assign(sizes: &[Size], targets: &[Space]) -> Layout {
    let mut remaining = BTreeMap::<[u8; 32], u64>::new();
    for target in targets {
        remaining
            .entry(target.pool)
            .and_modify(|free| *free = (*free).min(target.available))
            .or_insert(target.available);
    }
    let free = targets
        .iter()
        .map(|target| remaining[&target.pool])
        .collect();
    let mut owner = vec![None; sizes.len()];
    let mut planned = vec![0u64; targets.len()];
    let mut order = (0..sizes.len()).collect::<Vec<_>>();
    order.sort_by_key(|&index| std::cmp::Reverse(sizes[index].bytes));
    for index in order {
        let best = targets
            .iter()
            .enumerate()
            .filter_map(|(slot, target)| {
                let staging = if planned[slot] == 0 {
                    reserve(target.unit)?
                } else {
                    0
                };
                let cost = sizes[index].estimate(target.unit)?.checked_add(staging)?;
                let spare = remaining[&target.pool].checked_sub(cost)?;
                // Compare payload budgets first. Spread equal candidates across
                // folders in the same pool without inventing additional capacity.
                Some((spare.saturating_add(staging), planned[slot], slot, cost))
            })
            .min();
        if let Some((_, _, slot, cost)) = best {
            *remaining.get_mut(&targets[slot].pool).unwrap() -= cost;
            planned[slot] += cost;
            owner[index] = Some(slot);
        }
    }
    Layout {
        owner,
        planned,
        free,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn disk(id: u8, available: u64) -> Space {
        Space {
            pool: [id; 32],
            unit: 1,
            available,
        }
    }
    fn file(bytes: u64) -> Size {
        Size { bytes, entries: 1 }
    }

    #[test]
    fn placement_largest_first_reports_oversized_items_without_splitting_them() {
        let result = assign(
            &[file(3), file(7), file(9), file(2)],
            &[disk(1, 24), disk(2, 23)],
        );
        assert_eq!(result.owner, [Some(1), Some(0), None, Some(1)]);
        assert_eq!(result.planned, [24, 23]);
    }

    #[test]
    fn placement_does_not_double_count_folders_or_apfs_volumes_in_the_same_pool() {
        let result = assign(&[file(20), file(20)], &[disk(1, 45), disk(1, 99)]);
        assert_eq!(result.owner, [Some(0), None]);
        assert_eq!(result.free, [45, 45]);
        let result = assign(&[file(2), file(2)], &[disk(1, 38), disk(1, 38)]);
        assert_eq!(result.owner, [Some(0), Some(1)]);
        assert_eq!(result.planned, [19, 19]);
    }

    #[test]
    fn placement_rounds_up_and_refuses_incomplete_or_overflowed_capacity() {
        assert_eq!(
            Size {
                bytes: 4097,
                entries: 3
            }
            .estimate(4096),
            Some(5 * 4096)
        );
        assert_eq!(file(0).estimate(4096), Some(4096));
        assert!(file(u64::MAX).estimate(4096).is_none());
        assert!(file(2).estimate(0).is_none());
        let result = assign(&[file(u64::MAX), file(0)], &[disk(1, 16), disk(2, 0)]);
        assert_eq!(result.owner, [None, None]);
    }

    #[test]
    fn placement_predictable_budget_for_many_small_inputs() {
        for n in 0..=48 {
            let sizes = (0..n).map(|i| file((i * 13) % 31)).collect::<Vec<_>>();
            let targets = [disk(1, 95), disk(2, 71), disk(1, 155), disk(3, 110)];
            let result = assign(&sizes, &targets);
            assert!(result.planned[0] + result.planned[2] <= 95);
            assert!(result.planned[1] <= 71 && result.planned[3] <= 110);
            for slot in 0..targets.len() {
                let total = result
                    .owner
                    .iter()
                    .enumerate()
                    .filter(|(_, owner)| **owner == Some(slot))
                    .map(|(index, _)| sizes[index].estimate(1).unwrap())
                    .sum::<u64>();
                assert_eq!(
                    result.planned[slot],
                    if total == 0 { 0 } else { total + 16 }
                );
            }
            assert_eq!(result.owner, assign(&sizes, &targets).owner);
        }
    }
}
