//! Grid placement and directional focus. Pure, so it can be tested without a screen.
use super::Dir;
use crate::model::{ItemRef, Placed};
use std::collections::HashSet;

type Cells = HashSet<(i32, i32, i32)>;

fn cells(p: &Placed) -> impl Iterator<Item = (i32, i32, i32)> + '_ {
    (0..p.w).flat_map(move |x| (0..p.h).map(move |y| (p.page, p.col + x, p.row + y)))
}

fn fits(p: &Placed, cols: i32, rows: i32, used: &Cells) -> bool {
    p.page >= 0 && p.col >= 0 && p.row >= 0 && p.col + p.w <= cols && p.row + p.h <= rows && cells(p).all(|c| !used.contains(&c))
}

/// Keep every saved position that is still valid, then put the rest into the first free cells.
pub fn pack(saved: &[Placed], rest: &[(ItemRef, (i32, i32))], cols: i32, rows: i32) -> Vec<Placed> {
    let mut used = Cells::new();
    let mut out: Vec<Placed> = Vec::with_capacity(saved.len() + rest.len());
    let mut homeless = vec![];
    for p in saved {
        let p = Placed { w: p.w.clamp(1, cols), h: p.h.clamp(1, rows), ..p.clone() };
        if fits(&p, cols, rows, &used) { used.extend(cells(&p)); out.push(p) } else { homeless.push((p.item, (p.w, p.h))) }
    }
    let per_page = cols * rows;
    // Everything before this cell is taken, which keeps large libraries linear.
    let mut full = 0;
    for (item, (w, h)) in homeless.iter().chain(rest) {
        let (w, h) = ((*w).clamp(1, cols), (*h).clamp(1, rows));
        while used.contains(&(full / per_page, full % per_page % cols, full % per_page / cols)) { full += 1 }
        let mut at = full;
        loop {
            let p = Placed { item: item.clone(), page: at / per_page, col: at % per_page % cols, row: at % per_page / cols, w, h };
            if fits(&p, cols, rows, &used) { used.extend(cells(&p)); out.push(p); break }
            at += 1;
        }
    }
    out.sort_by_key(|p| (p.page, p.row, p.col));
    out
}

/// Move or resize one item; whatever it lands on is re-packed.
pub fn place(all: &[Placed], new: Placed, cols: i32, rows: i32) -> Vec<Placed> {
    let mut keep = vec![Placed { w: new.w.min(cols), h: new.h.min(rows), col: new.col.clamp(0, (cols - new.w).max(0)),
        row: new.row.clamp(0, (rows - new.h).max(0)), page: new.page.max(0), item: new.item.clone() }];
    keep.extend(all.iter().filter(|p| p.item != new.item).cloned());
    pack(&keep, &[], cols, rows)
}

pub fn at(all: &[Placed], page: i32, col: i32, row: i32) -> Option<usize> {
    all.iter().position(|p| p.page == page && (p.col..p.col + p.w).contains(&col) && (p.row..p.row + p.h).contains(&row))
}

/// Next item in a direction. `lane` is the row (or absolute column) the user is travelling along,
/// so crossing a large tile does not shift them to a different line.
pub fn step(all: &[Placed], cols: i32, cur: usize, dir: Dir, lane: &mut (i32, i32)) -> Option<usize> {
    let c = all.get(cur)?;
    let abs = |p: &Placed| p.page * cols + p.col;
    let (cx, cy) = (abs(c), c.row);
    let gap = |v: i32, lo: i32, len: i32| if v < lo { lo - v } else if v >= lo + len { v - lo - len + 1 } else { 0 };
    let best = all.iter().enumerate().filter(|(i, _)| *i != cur).filter_map(|(i, p)| {
        let x = abs(p);
        // (distance along the direction, distance from the lane); vertical moves stay on the page
        let (d, off) = match dir {
            Dir::Right => (x - (cx + c.w - 1), gap(lane.1, p.row, p.h)),
            Dir::Left => (cx - (x + p.w - 1), gap(lane.1, p.row, p.h)),
            Dir::Down if p.page == c.page => (p.row - (cy + c.h - 1), gap(lane.0, x, p.w)),
            Dir::Up if p.page == c.page => (cy - (p.row + p.h - 1), gap(lane.0, x, p.w)),
            _ => return None,
        };
        (d > 0).then_some((if matches!(dir, Dir::Left | Dir::Right) { off * 1000 + d } else { d * 1000 + off }, i))
    }).min()?;
    let p = &all[best.1];
    match dir {
        Dir::Left | Dir::Right => lane.0 = if dir == Dir::Right { abs(p) } else { abs(p) + p.w - 1 },
        _ => lane.1 = if dir == Dir::Down { p.row } else { p.row + p.h - 1 },
    }
    if gap(lane.1, p.row, p.h) > 0 { lane.1 = p.row }
    if gap(lane.0, abs(p), p.w) > 0 { lane.0 = abs(p) }
    Some(best.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn g(i: i64) -> ItemRef { ItemRef::Game(i) }
    fn overlap_free(v: &[Placed]) { let mut u = Cells::new(); for p in v { for c in cells(p) { assert!(u.insert(c), "{c:?} used twice") } } }

    #[test]
    fn packs_without_overlap_and_keeps_saved() {
        let saved = [Placed { item: g(1), page: 0, col: 1, row: 0, w: 2, h: 2 }, Placed { item: g(2), page: 0, col: 2, row: 1, w: 1, h: 1 }];
        let rest: Vec<_> = (3..5000).map(|i| (g(i), if i % 7 == 0 { (2, 1) } else { (1, 1) })).collect();
        let v = pack(&saved, &rest, 5, 2);
        assert_eq!(v.len(), 4999);
        overlap_free(&v);
        assert!(v.contains(&saved[0]));
        assert!(v.iter().all(|p| p.col + p.w <= 5 && p.row + p.h <= 2));
    }

    #[test]
    fn oversized_items_shrink_to_a_smaller_grid() {
        let v = pack(&[Placed { item: g(1), page: 0, col: 4, row: 2, w: 3, h: 3 }], &[(g(2), (9, 9))], 3, 1);
        overlap_free(&v);
        assert!(v.iter().all(|p| p.w <= 3 && p.h == 1));
    }

    #[test]
    fn placing_displaces_but_never_loses() {
        let v = pack(&[], &(0..6).map(|i| (g(i), (1, 1))).collect::<Vec<_>>(), 3, 2);
        let v = place(&v, Placed { item: g(5), page: 0, col: 2, row: 1, w: 2, h: 2 }, 3, 2);
        overlap_free(&v);
        assert_eq!(v.len(), 6);
        let p = v.iter().find(|p| p.item == g(5)).unwrap();
        assert_eq!((p.col, p.row, p.w, p.h), (1, 0, 2, 2));
    }

    #[test]
    fn every_item_is_reachable_and_lanes_hold() {
        let v = pack(&[], &[(g(0), (1, 1)), (g(1), (2, 2)), (g(2), (1, 1)), (g(3), (1, 1)), (g(4), (1, 1)), (g(5), (1, 1))], 4, 2);
        let mut seen = HashSet::from([0usize]);
        let mut todo = vec![0usize];
        while let Some(i) = todo.pop() {
            for d in [Dir::Up, Dir::Down, Dir::Left, Dir::Right] {
                let mut lane = (v[i].page * 4 + v[i].col, v[i].row);
                if let Some(n) = step(&v, 4, i, d, &mut lane) && seen.insert(n) { todo.push(n) }
            }
        }
        assert_eq!(seen.len(), v.len());
        // Row 1, across the 2x2 tile, and still on row 1.
        let start = at(&v, 0, 0, 1).unwrap();
        let mut lane = (0, 1);
        let a = step(&v, 4, start, Dir::Right, &mut lane).unwrap();
        assert_eq!(v[a].item, g(1));
        let b = step(&v, 4, a, Dir::Right, &mut lane).unwrap();
        assert_eq!((v[b].col, v[b].row), (3, 1));
    }
}
