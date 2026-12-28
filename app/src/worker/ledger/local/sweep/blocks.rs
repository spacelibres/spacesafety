//! Visit each block pair once. Finish each row with its neighbour so the
//! next row can take ownership of it. No cache survives the transaction.
use super::*;

pub(super) fn visit<S, B>(
    state: &mut S,
    range: std::ops::Range<usize>,
    n: usize,
    k: usize,
    mut load: impl FnMut(&mut S, usize) -> Result<B>,
    mut pair: impl FnMut(&mut S, usize, &B, usize, &B) -> Result<()>,
) -> Result<()> {
    let mut carry = None;
    for i in range.step_by(k) {
        let left = match carry.take() {
            Some(block) => block,
            None => load(state, i)?,
        };
        pair(state, i, &left, i, &left)?;
        for j in (i + k..n).step_by(k).rev() {
            let right = load(state, j)?;
            pair(state, i, &left, j, &right)?;
            if j == i + k {
                carry = Some(right)
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    struct Resident<'a>(&'a Cell<usize>, usize);
    impl Drop for Resident<'_> {
        fn drop(&mut self) {
            self.0.set(self.0.get() - 1)
        }
    }
    #[test]
    fn exact_coverage_without_third_block() -> Result<()> {
        let live = Cell::new(0);
        for n in 0..18 {
            for k in 1..=8 {
                for start in 0..=n {
                    for end in start..=n {
                        let mut count = 0;
                        let mut seen = Vec::new();
                        visit(
                            &mut seen,
                            start..end,
                            n,
                            k,
                            |_, i| {
                                live.set(live.get() + 1);
                                assert!(live.get() <= 2);
                                count += 1;
                                Ok(Resident(&live, i))
                            },
                            |out, i, a, j, b| {
                                assert_eq!((i, j), (a.1, b.1));
                                for x in i..end.min(i + k) {
                                    for y in j.max(x + 1)..n.min(j + k) {
                                        out.push((x, y))
                                    }
                                }
                                Ok(())
                            },
                        )?;
                        assert_eq!(live.get(), 0);
                        seen.sort_unstable();
                        let expected: Vec<_> = (start..end)
                            .flat_map(|i| (i + 1..n).map(move |j| (i, j)))
                            .collect();
                        assert_eq!(seen, expected);
                        let old: usize = (start..end).step_by(k).map(|i| (n - i).div_ceil(k)).sum();
                        assert_eq!(count, old - ((end - start).div_ceil(k)).saturating_sub(1));
                    }
                }
            }
        }
        Ok(())
    }
}
