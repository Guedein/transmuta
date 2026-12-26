//! The outline of the blocks the Philosopher's Stone would change: the faces and edges that can
//! be seen, each once. Every block's own six faces and twelve edges were more than a frame takes.
//! No game types here.

use std::array::from_fn;

/// A point of the world.
pub type Point = [f64; 3];

/// What to draw around some blocks.
#[derive(Debug, Default)]
pub struct Outline {
    pub faces: Vec<[Point; 4]>,
    pub edges: Vec<[Point; 2]>,
}

/// How far the outline stands off the blocks, which would hide parts of it otherwise.
const OFF: f64 = 0.002;

/// The outline of `blocks`, which must be close together: it looks at the whole box around them.
pub fn around(blocks: &[[i32; 3]]) -> Outline {
    let mut out = Outline::default();
    let Some(first) = blocks.first() else {
        return out;
    };
    let (mut low, mut high) = (*first, *first);
    for at in blocks {
        low = from_fn(|axis| low[axis].min(at[axis]));
        high = from_fn(|axis| high[axis].max(at[axis]));
    }
    let size: [usize; 3] = from_fn(|axis| (high[axis] - low[axis]) as usize + 1);
    let index = |at: [i32; 3]| {
        (0..3).try_fold(0, |index, axis| {
            let along = usize::try_from(at[axis] - low[axis]).ok()?;
            (along < size[axis]).then_some(index * size[axis] + along)
        })
    };
    let mut cells = vec![false; size.iter().product()];
    for i in blocks.iter().filter_map(|at| index(*at)) {
        cells[i] = true;
    }
    let has = |at| index(at).is_some_and(|i| cells[i]);

    for x in low[0]..=high[0] + 1 {
        for y in low[1]..=high[1] + 1 {
            for z in low[2]..=high[2] + 1 {
                for axis in 0..3 {
                    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                    let at = [x, y, z];
                    let step = |along: i32, du: i32, dv: i32| {
                        let mut to = at;
                        to[axis] += along;
                        to[u] += du;
                        to[v] += dv;
                        to
                    };
                    let point = |along: f64, du: f64, dv: f64| {
                        let mut to = at.map(f64::from);
                        to[axis] += along;
                        to[u] += du;
                        to[v] += dv;
                        to
                    };

                    // The face between the block before this corner and the one after it.
                    let before = has(step(-1, 0, 0));
                    if before != has(at) {
                        let off = if before { OFF } else { -OFF };
                        let (a, b) = (-OFF, 1.0 + OFF);
                        out.faces.push(
                            [(a, a), (b, a), (b, b), (a, b)].map(|(du, dv)| point(off, du, dv)),
                        );
                    }

                    // The edge that starts at this corner, pushed to where it is seen from.
                    let mut edge = |du: i32, dv: i32| {
                        let (du, dv) = (f64::from(du) * OFF, f64::from(dv) * OFF);
                        let ends = [-OFF, 1.0 + OFF];
                        out.edges.push(ends.map(|along| point(along, du, dv)));
                    };
                    let empty = || {
                        [(1, 1), (1, -1), (-1, 1), (-1, -1)]
                            .into_iter()
                            .filter(|side: &(i32, i32)| !has(step(0, side.0.min(0), side.1.min(0))))
                    };
                    let (du, dv) =
                        empty().fold((0, 0), |sum, side| (sum.0 + side.0, sum.1 + side.1));
                    match (empty().count(), du, dv) {
                        (0 | 4, ..) => {}
                        // Two blocks that touch by this edge alone: it is seen from both sides.
                        (_, 0, 0) => empty().for_each(|(du, dv)| edge(du, dv)),
                        _ => edge(du.signum(), dv.signum()),
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// The most faces, and the most edges, Horizon draws in a frame.
    const FRAME: usize = 4096;

    /// The blocks of a 9-wide cube, the stone's largest, that `keep` picks.
    fn cube(keep: impl Fn([i32; 3]) -> bool) -> Vec<[i32; 3]> {
        (0..729)
            .map(|i| [i / 81 - 4, i / 9 % 9 + 60, i % 9 - 30])
            .filter(|at| keep(*at))
            .collect()
    }

    fn counts(blocks: &[[i32; 3]]) -> (usize, usize) {
        let outline = around(blocks);
        (outline.faces.len(), outline.edges.len())
    }

    #[test]
    fn a_block_alone_has_its_whole_box() {
        let outline = around(&[[-3, 64, 7]]);
        assert_eq!((outline.faces.len(), outline.edges.len()), (6, 12));
        let (low, high) = ([-3.002, 63.998, 6.998], [-1.998, 65.002, 8.002]);
        let corner = |p: &Point| {
            (0..3).all(|a| (p[a] - low[a]).abs() < 1e-9 || (p[a] - high[a]).abs() < 1e-9)
        };
        assert!(outline.faces.iter().flatten().all(corner));
        assert!(outline.edges.iter().flatten().all(corner));
        assert_eq!(counts(&[]), (0, 0));
    }

    #[test]
    fn only_what_can_be_seen_is_outlined() {
        // A full cube: its skin, nothing between its blocks.
        assert_eq!(counts(&cube(|_| true)), (6 * 81, 972));
        // A tunnel one wide and two high goes through: its walls are there too.
        let tunnel = cube(|[x, y, _]| !(x == 0 && (y == 64 || y == 65)));
        assert_eq!(counts(&tunnel).0, 6 * 81 - 4 + 6 * 9);
    }

    #[test]
    fn the_faces_are_those_of_each_block_that_touch_no_other() {
        // Blocks here and there, always the same ones.
        let blocks = cube(|[x, y, z]| (x * 7 + y * 13 + z * 29 + x * y * z).rem_euclid(5) < 2);
        let all: BTreeSet<[i32; 3]> = blocks.iter().copied().collect();
        let mut expected = BTreeSet::new();
        for at in &blocks {
            for axis in 0..3 {
                for side in [-1, 1] {
                    let mut next = *at;
                    next[axis] += side;
                    if !all.contains(&next) {
                        let mut middle = at.map(|v| i64::from(v) * 1000 + 500);
                        middle[axis] += i64::from(side) * 502;
                        expected.insert(middle);
                    }
                }
            }
        }
        let faces = around(&blocks).faces;
        let middle = |face: &[Point; 4]| -> [i64; 3] {
            from_fn(|a| (face.iter().map(|p| p[a]).sum::<f64>() * 250.0).round() as i64)
        };
        assert_eq!(faces.len(), expected.len());
        assert_eq!(faces.iter().map(middle).collect::<BTreeSet<_>>(), expected);
    }

    #[test]
    fn a_frame_has_room_for_any_shape() {
        let holed = [
            cube(|_| true),
            cube(|[x, y, _]| !(x == 0 && (y == 64 || y == 65))),
            cube(|[x, y, z]| (x * 7 + y * 13 + z * 29 + x * y * z).rem_euclid(5) < 2),
            cube(|[_, y, _]| y % 2 == 0),
        ];
        for blocks in holed {
            let (faces, edges) = counts(&blocks);
            assert!(
                faces <= FRAME && edges <= FRAME,
                "{faces} faces, {edges} edges"
            );
        }
        // The worst of all for the faces: every other block.
        assert!(counts(&cube(|at| at.iter().sum::<i32>() % 2 == 0)).0 <= FRAME);
    }

    #[test]
    fn an_edge_is_pushed_to_where_it_is_seen_from() {
        // Where the edges along z that start at 0, 0, 0 are, in thousandths.
        let of = |blocks: &[[i32; 2]]| -> BTreeSet<[i32; 2]> {
            let blocks: Vec<_> = blocks.iter().map(|[x, y]| [*x, *y, 0]).collect();
            let near = |p: &Point| p.iter().all(|v| v.abs() < 0.01);
            let along = |e: &&[Point; 2]| near(&e[0]) && e[1][2] > 0.9;
            let edges = around(&blocks).edges;
            let place = |e: &[Point; 2]| [0, 1].map(|a| (e[0][a] * 1000.0).round() as i32);
            edges.iter().filter(along).map(place).collect()
        };
        let [a, b, c, d] = [[-1, -1], [0, -1], [-1, 0], [0, 0]];
        // A corner, a flat side, a hollow, and two blocks that touch by the edge alone.
        assert_eq!(of(&[a]), [[2, 2]].into());
        assert_eq!(of(&[a, b]), [[0, 2]].into());
        assert_eq!(of(&[a, b, c]), [[2, 2]].into());
        assert_eq!(of(&[a, d]), [[2, -2], [-2, 2]].into());
        assert_eq!(of(&[a, b, c, d]), [].into());
    }
}
