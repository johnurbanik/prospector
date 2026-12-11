//! Ulrich Junker's QUICKXPLAIN (AAAI 2004): Preferred Minimal Conflict Finder.
//!
//! Generic over any monotonic feasibility oracle `is_consistent(&[C]) -> bool`
//! in O(k * log(n / k)) oracle checks using only an ordinal priority ordering.

/// Return the unique <_{antilex}-preferred minimal conflict subset of `prioritized_constraints`.
///
/// `prioritized_constraints` is ordered from MOST important (`[0]`) to LEAST important (`[n-1]`).
pub fn quickxplain<C, F>(
    background: &[C],
    prioritized_constraints: &[C],
    is_consistent: &mut F,
) -> Result<Vec<C>, &'static str>
where
    C: Clone,
    F: FnMut(&[C]) -> bool,
{
    if prioritized_constraints.is_empty() {
        return Ok(Vec::new());
    }
    let mut all = Vec::with_capacity(background.len() + prioritized_constraints.len());
    all.extend_from_slice(background);
    all.extend_from_slice(prioritized_constraints);
    if is_consistent(&all) {
        return Ok(Vec::new());
    }
    if !is_consistent(background) {
        return Err("Background constraints B are already inconsistent.");
    }
    Ok(qx_rec(
        background,
        background,
        prioritized_constraints,
        is_consistent,
    ))
}

fn qx_rec<C, F>(b: &[C], delta: &[C], c: &[C], is_consistent: &mut F) -> Vec<C>
where
    C: Clone,
    F: FnMut(&[C]) -> bool,
{
    if !delta.is_empty() && !is_consistent(b) {
        return Vec::new();
    }
    if c.len() == 1 {
        return c.to_vec();
    }

    let mid = c.len() / 2;
    let (c1, c2) = c.split_at(mid);

    let mut b_plus_c1 = Vec::with_capacity(b.len() + c1.len());
    b_plus_c1.extend_from_slice(b);
    b_plus_c1.extend_from_slice(c1);
    let delta2 = qx_rec(&b_plus_c1, c1, c2, is_consistent);

    let mut b_plus_d2 = Vec::with_capacity(b.len() + delta2.len());
    b_plus_d2.extend_from_slice(b);
    b_plus_d2.extend_from_slice(&delta2);
    let mut delta1 = qx_rec(&b_plus_d2, &delta2, c1, is_consistent);

    delta1.extend(delta2);
    delta1
}
