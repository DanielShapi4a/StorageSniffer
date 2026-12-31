//! Places a folder's contents as blocks inside blocks, sized by the space they take.

use crate::kind::{self, Kind};
use crate::tree::{NodeId, ROOT, Tree};

/// Height of the name strip on a folder's block.
pub const HEAD: f32 = 20.0;
/// Smaller blocks than this can't be seen or clicked, so they aren't sent.
const MIN: f32 = 3.0;

#[derive(Clone, Copy, Debug)]
pub struct Block {
    pub id: NodeId,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub depth: u8,
    pub kind: Kind,
    /// Has a name strip, with its contents drawn below it.
    pub open: bool,
}

#[derive(Clone, Copy)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// Blocks for everything inside `id`, parents before their contents.
pub fn blocks(tree: &Tree, id: NodeId, w: f32, h: f32, max_depth: u8) -> Vec<Block> {
    let mut out = Vec::new();
    let kind = (id != ROOT).then(|| kind::of(tree, id));
    let all = Rect {
        x: 0.0,
        y: 0.0,
        w,
        h,
    };
    fill(tree, id, all, 0, max_depth, kind, &mut out);
    out
}

fn fill(
    tree: &Tree,
    id: NodeId,
    mut area: Rect,
    depth: u8,
    max: u8,
    kind: Option<Kind>,
    out: &mut Vec<Block>,
) {
    let kids = tree.children(id);
    let mut left: f64 = kids.iter().map(|&k| tree.disk(k) as f64).sum();
    let mut at = 0;
    // Squarified: grow a row while its blocks get closer to squares, then start the next row.
    while at < kids.len() && left > 0.0 && area.w >= MIN && area.h >= MIN {
        let scale = area.w as f64 * area.h as f64 / left;
        let side = area.w.min(area.h) as f64;
        let (mut n, mut sum, mut worst) = (0, 0.0, f64::MAX);
        let biggest = tree.disk(kids[at]) as f64 * scale;
        for &k in &kids[at..] {
            let a = tree.disk(k) as f64 * scale;
            if a <= 0.0 {
                break;
            }
            let s = sum + a;
            let next = (side * side * biggest / (s * s)).max(s * s / (side * side * a));
            if next > worst {
                break;
            }
            (n, sum, worst) = (n + 1, s, next);
        }
        if n == 0 {
            break;
        }
        let thick = (sum / side) as f32;
        let wide = area.w >= area.h;
        let mut along = 0.0;
        for &k in &kids[at..at + n] {
            let len = (tree.disk(k) as f64 * scale / sum * side) as f32;
            let r = if wide {
                Rect {
                    x: area.x,
                    y: area.y + along,
                    w: thick,
                    h: len,
                }
            } else {
                Rect {
                    x: area.x + along,
                    y: area.y,
                    w: len,
                    h: thick,
                }
            };
            along += len;
            if r.w < MIN || r.h < MIN {
                continue;
            }
            let kind = kind.unwrap_or_else(|| kind::top(tree, k));
            let open = depth < max
                && r.w >= 56.0
                && r.h >= HEAD * 2.0
                && !tree.children(k).is_empty()
                && tree.disk(k) > 0;
            out.push(Block {
                id: k,
                x: r.x,
                y: r.y,
                w: r.w,
                h: r.h,
                depth,
                kind,
                open,
            });
            if open {
                let inner = Rect {
                    x: r.x + 1.0,
                    y: r.y + HEAD,
                    w: r.w - 3.0,
                    h: r.h - HEAD - 2.0,
                };
                fill(tree, k, inner, depth + 1, max, Some(kind), out);
            }
        }
        if wide {
            area.x += thick;
            area.w -= thick;
        } else {
            area.y += thick;
            area.h -= thick;
        }
        left -= sum / scale;
        at += n;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::{DIR, Names, Raw};

    fn tree() -> Tree {
        let mut n = Names::default();
        let mut raw = Vec::new();
        let mut add = |name: &str, parent, disk, flags| {
            raw.push(Raw {
                name: n.push(name),
                parent,
                size: disk,
                disk,
                modified: 0,
                flags,
            })
        };
        add("C:", 0, 0, DIR);
        add("Windows", 0, 0, DIR);
        add("System32", 1, 600, DIR);
        add("$Recycle.Bin", 0, 50, DIR);
        add("Users", 0, 0, DIR);
        for i in 0..40 {
            add(&format!("f{i}"), 4, 10 + i * 3, 0);
        }
        add("empty", 4, 0, 0);
        Tree::build(raw, n)
    }

    #[test]
    fn blocks_fill_the_area_in_proportion() {
        let t = tree();
        let b = blocks(&t, ROOT, 1000.0, 500.0, 0);
        assert_eq!(b.len(), 3);
        let total = t.disk(ROOT) as f32;
        for b in &b {
            let want = t.disk(b.id) as f32 / total * 500_000.0;
            assert!((b.w * b.h - want).abs() < want * 0.01, "{b:?} {want}");
        }
    }

    #[test]
    fn blocks_stay_inside_their_folder_and_never_overlap() {
        let t = tree();
        let b = blocks(&t, ROOT, 1000.0, 500.0, 5);
        assert!(b.iter().any(|b| b.depth == 1));
        for a in &b {
            assert!(a.x >= 0.0 && a.y >= 0.0 && a.x + a.w <= 1000.1 && a.y + a.h <= 500.1);
            for c in &b {
                if a.id != c.id && t.parent(a.id) == t.parent(c.id) {
                    let apart = a.x + a.w <= c.x + 0.01
                        || c.x + c.w <= a.x + 0.01
                        || a.y + a.h <= c.y + 0.01
                        || c.y + c.h <= a.y + 0.01;
                    assert!(apart, "{a:?} {c:?}");
                }
                if t.parent(a.id) == Some(c.id) {
                    assert!(a.y >= c.y + HEAD && a.y + a.h <= c.y + c.h + 0.1);
                    assert!(a.x >= c.x && a.x + a.w <= c.x + c.w + 0.1);
                }
            }
        }
    }

    #[test]
    fn marks_what_must_stay() {
        let t = tree();
        let of = |p: &[&str]| kind::of(&t, t.find(p.iter().copied()).unwrap());
        assert_eq!(of(&["Windows", "System32"]), Kind::Protected);
        assert_eq!(of(&["$Recycle.Bin"]), Kind::RecycleBin);
        assert_eq!(of(&["Users", "f3"]), Kind::Other);
    }
}
