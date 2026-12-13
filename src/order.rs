//! Outlines and "printing" order, like a 3D printer: the outlines are traced first, a pen
//! following each line and moving to the nearest next one, then the fill grows outward from
//! those lines in rings, in the order they were traced.
//!
//! The PNG map matches what mi-shell's print shader (shaders/print.frag) reads, per pixel:
//!   R,G  when the cell is drawn, 16 bits (0 = first) within its phase
//!   B    255 if the cell is outline
//!   outside the grid: (255, 255, 0), drawn last

use crate::analyze::CellEdges;
use image::{Rgba, RgbaImage};
use std::collections::{BinaryHeap, VecDeque};

const N8: [(isize, isize); 8] = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)];

/// Outline cells, Canny-style on the cell grid:
/// 1. thin: a cell stays only if its edge is at least as strong as both neighbours across
///    the edge (along the gradient), so a contour is one cell wide, not a band
/// 2. hysteresis: cells above the strong threshold (the `amount` fraction) start lines,
///    which then extend through cells above half of it, so strokes stay long and connected
/// 3. lines shorter than `min_len` cells are dropped (specks)
///
/// Border cells never count: the image's edge isn't a contour.
pub fn outline_mask(e: &CellEdges, cols: usize, rows: usize, amount: f32, min_len: usize) -> Vec<bool> {
    let n = cols * rows;
    let at = |x: isize, y: isize| -> f32 {
        if x < 0 || y < 0 || x >= cols as isize || y >= rows as isize { 0.0 } else { e.mag[y as usize * cols + x as usize] }
    };
    let thin: Vec<bool> = (0..n)
        .map(|i| {
            let (x, y) = ((i % cols) as isize, (i / cols) as isize);
            if border(x as usize, y as usize, cols, rows) {
                return false;
            }
            // gradient direction to one of 4 neighbour pairs (y grows downward)
            let a = e.angle[i].to_degrees();
            let (dx, dy) = if a.abs() < 22.5 {
                (1, 0)
            } else if a.abs() > 67.5 {
                (0, 1)
            } else if a > 0.0 {
                (1, 1)
            } else {
                (1, -1)
            };
            let m = e.mag[i];
            m >= at(x + dx, y + dy) && m >= at(x - dx, y - dy)
        })
        .collect();
    let kept: Vec<f32> = (0..n).filter(|&i| thin[i]).map(|i| e.mag[i]).collect();
    // `amount` is a share of all cells; thinning keeps fewer, so take it from those kept
    let share = (amount * n as f32 / kept.len().max(1) as f32).min(1.0);
    let hi = crate::analyze::percentile(&kept, 1.0 - share * 0.6).max(0.05);
    let lo = hi * 0.5;
    let mut mask = vec![false; n];
    let mut q: VecDeque<usize> = (0..n).filter(|&i| thin[i] && e.mag[i] >= hi).collect();
    q.iter().for_each(|&i| mask[i] = true);
    while let Some(c) = q.pop_front() {
        for (nb, _) in neighbours(c, cols, rows) {
            if !mask[nb] && thin[nb] && e.mag[nb] >= lo {
                mask[nb] = true;
                q.push_back(nb);
            }
        }
    }
    for comp in components(&mask, cols, rows) {
        if comp.len() < min_len {
            comp.iter().for_each(|&i| mask[i] = false);
        }
    }
    mask
}

fn border(x: usize, y: usize, cols: usize, rows: usize) -> bool {
    x == 0 || y == 0 || x + 1 == cols || y + 1 == rows
}

fn neighbours(i: usize, cols: usize, rows: usize) -> impl Iterator<Item = (usize, (isize, isize))> {
    let (x, y) = ((i % cols) as isize, (i / cols) as isize);
    N8.into_iter().filter_map(move |d| {
        let (nx, ny) = (x + d.0, y + d.1);
        (nx >= 0 && ny >= 0 && (nx as usize) < cols && (ny as usize) < rows).then(|| (ny as usize * cols + nx as usize, d))
    })
}

/// 8-connected components of the mask, each in reading order of its first cell.
fn components(mask: &[bool], cols: usize, rows: usize) -> Vec<Vec<usize>> {
    let mut seen = vec![false; mask.len()];
    let mut out = Vec::new();
    for s in 0..mask.len() {
        if !mask[s] || seen[s] {
            continue;
        }
        seen[s] = true;
        let (mut q, mut comp) = (VecDeque::from([s]), Vec::new());
        while let Some(c) = q.pop_front() {
            comp.push(c);
            for (n, _) in neighbours(c, cols, rows) {
                if mask[n] && !seen[n] {
                    seen[n] = true;
                    q.push_back(n);
                }
            }
        }
        out.push(comp);
    }
    out
}

/// The order outline cells are traced in (index into the grid), pen-style.
pub fn trace(mask: &[bool], cols: usize, rows: usize) -> Vec<usize> {
    let comps = components(mask, cols, rows);
    let mut done = vec![false; comps.len()];
    let mut visited = vec![false; mask.len()];
    let mut path = Vec::new();
    let dist2 = |a: usize, b: usize| {
        let (dx, dy) = ((a % cols) as isize - (b % cols) as isize, (a / cols) as isize - (b / cols) as isize);
        dx * dx + dy * dy
    };
    let degree = |c: usize| neighbours(c, cols, rows).filter(|&(n, _)| mask[n]).count();
    let mut pen = 0usize; // top-left
    for _ in 0..comps.len() {
        // next line: the one with a cell nearest the pen; start at an end of it if it has ends
        let (ci, _) = comps
            .iter()
            .enumerate()
            .filter(|(i, _)| !done[*i])
            .map(|(i, c)| (i, c.iter().map(|&k| dist2(k, pen)).min().unwrap()))
            .min_by_key(|&(_, d)| d)
            .unwrap();
        done[ci] = true;
        let comp = &comps[ci];
        let ends: Vec<usize> = comp.iter().copied().filter(|&c| degree(c) <= 1).collect();
        let pool = if ends.is_empty() { comp } else { &ends };
        let mut cur = *pool.iter().min_by_key(|&&c| dist2(c, pen)).unwrap();
        let mut dir: Option<(isize, isize)> = None;
        let mut left = comp.len();
        loop {
            visited[cur] = true;
            path.push(cur);
            left -= 1;
            if left == 0 {
                break;
            }
            // keep going straight if possible: the smallest turn from the current direction
            let next = neighbours(cur, cols, rows)
                .filter(|&(n, _)| mask[n] && !visited[n])
                .min_by_key(|&(_, d)| match dir {
                    Some(p) => turn(p, d),
                    None => 0,
                });
            if let Some((n, d)) = next {
                dir = Some(d);
                cur = n;
                continue;
            }
            // dead end: the pen goes back along the line to the nearest cell not drawn yet
            match nearest_unvisited(cur, mask, &visited, cols, rows) {
                Some(n) => {
                    dir = None;
                    cur = n;
                }
                None => break,
            }
        }
        pen = cur;
    }
    path
}

/// Turn between two of the 8 directions, 0 (straight) .. 4 (back).
fn turn(a: (isize, isize), b: (isize, isize)) -> u8 {
    let idx = |d| N8.iter().position(|&n| n == d).unwrap() as i32;
    let t = (idx(a) - idx(b)).rem_euclid(8);
    t.min(8 - t) as u8
}

fn nearest_unvisited(from: usize, mask: &[bool], visited: &[bool], cols: usize, rows: usize) -> Option<usize> {
    let mut seen = vec![false; mask.len()];
    let mut q = VecDeque::from([from]);
    seen[from] = true;
    while let Some(c) = q.pop_front() {
        if !visited[c] {
            return Some(c);
        }
        for (n, _) in neighbours(c, cols, rows) {
            if mask[n] && !seen[n] {
                seen[n] = true;
                q.push_back(n);
            }
        }
    }
    None
}

/// When each cell is drawn, 0..1 within its phase: outline cells by tracing order; the fill
/// by distance to the nearest line (round rings) plus a little of that line's order, spread
/// so the same area is filled every second.
pub fn schedule(mask: &[bool], cols: usize, rows: usize) -> Vec<f32> {
    let path = trace(mask, cols, rows);
    let n = cols * rows;
    let last = path.len().saturating_sub(1).max(1) as f32;
    let mut src = vec![-1.0f32; n];
    for (k, &c) in path.iter().enumerate() {
        src[c] = k as f32 / last;
    }

    #[derive(PartialEq)]
    struct Item(f32, usize);
    impl Eq for Item {}
    impl PartialOrd for Item {
        fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
            Some(self.cmp(o))
        }
    }
    impl Ord for Item {
        fn cmp(&self, o: &Self) -> std::cmp::Ordering {
            o.0.total_cmp(&self.0) // min-heap
        }
    }
    let mut dist = vec![f32::INFINITY; n];
    let mut heap = BinaryHeap::new();
    for &c in &path {
        dist[c] = 0.0;
        heap.push(Item(0.0, c));
    }
    if path.is_empty() {
        // nothing to grow from: start at the center
        let c = rows / 2 * cols + cols / 2;
        dist[c] = 0.0;
        src[c] = 0.0;
        heap.push(Item(0.0, c));
    }
    while let Some(Item(d0, c)) = heap.pop() {
        if d0 > dist[c] {
            continue;
        }
        for (nb, d) in neighbours(c, cols, rows) {
            let nd = d0 + if d.0 != 0 && d.1 != 0 { std::f32::consts::SQRT_2 } else { 1.0 };
            if nd < dist[nb] {
                dist[nb] = nd;
                src[nb] = src[c];
                heap.push(Item(nd, nb));
            }
        }
    }
    let maxd = dist.iter().copied().filter(|d| d.is_finite()).fold(1.0f32, f32::max);
    let fill: Vec<f32> = (0..n).map(|i| dist[i] / maxd + 0.35 * src[i].max(0.0)).collect();
    let mut idx: Vec<usize> = (0..n).collect();
    idx.sort_by(|&a, &b| fill[a].total_cmp(&fill[b]));
    let mut t = vec![0.0f32; n];
    for (rank, &i) in idx.iter().enumerate() {
        t[i] = rank as f32 / (n - 1).max(1) as f32;
    }
    for i in 0..n {
        if mask[i] {
            t[i] = src[i];
        }
    }
    t
}

/// Order map PNG for mi-shell: `width` x `height`, grid at `offset`.
pub fn to_png(t: &[f32], mask: &[bool], cols: usize, rows: usize, cell: (u32, u32), size: (u32, u32), offset: (u32, u32)) -> RgbaImage {
    let mut img = RgbaImage::from_pixel(size.0, size.1, Rgba([255, 255, 0, 255]));
    for cy in 0..rows {
        for cx in 0..cols {
            let i = cy * cols + cx;
            let v = (t[i].clamp(0.0, 1.0) * 65535.0).round() as u32;
            let px = Rgba([(v >> 8) as u8, (v & 255) as u8, if mask[i] { 255 } else { 0 }, 255]);
            for y in 0..cell.1 {
                for x in 0..cell.0 {
                    let (px_x, px_y) = (offset.0 + cx as u32 * cell.0 + x, offset.1 + cy as u32 * cell.1 + y);
                    if px_x < size.0 && px_y < size.1 {
                        img.put_pixel(px_x, px_y, px);
                    }
                }
            }
        }
    }
    img
}
