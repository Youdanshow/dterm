//! Binary split tree describing how panes share a tab's area.

use ratatui::layout::Rect;

pub type PaneId = u64;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dir {
    /// Children sit side by side (the divider is vertical).
    Horizontal,
    /// Children are stacked (the divider is horizontal).
    Vertical,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug)]
pub enum Node {
    Leaf(PaneId),
    Split {
        dir: Dir,
        /// Share of the area given to `a`, in 0.1..=0.9.
        ratio: f32,
        a: Box<Node>,
        b: Box<Node>,
    },
}

fn split_area(area: Rect, dir: Dir, ratio: f32) -> (Rect, Rect) {
    match dir {
        Dir::Horizontal => {
            let w = area.width;
            let aw = if w < 2 {
                w
            } else {
                ((w as f32 * ratio).round() as u16).clamp(1, w - 1)
            };
            (
                Rect::new(area.x, area.y, aw, area.height),
                Rect::new(area.x + aw, area.y, w - aw, area.height),
            )
        }
        Dir::Vertical => {
            let h = area.height;
            let ah = if h < 2 {
                h
            } else {
                ((h as f32 * ratio).round() as u16).clamp(1, h - 1)
            };
            (
                Rect::new(area.x, area.y, area.width, ah),
                Rect::new(area.x, area.y + ah, area.width, h - ah),
            )
        }
    }
}

impl Node {
    pub fn layout(&self, area: Rect, out: &mut Vec<(PaneId, Rect)>) {
        match self {
            Node::Leaf(id) => out.push((*id, area)),
            Node::Split { dir, ratio, a, b } => {
                let (ra, rb) = split_area(area, *dir, *ratio);
                a.layout(ra, out);
                b.layout(rb, out);
            }
        }
    }

    pub fn contains(&self, target: PaneId) -> bool {
        match self {
            Node::Leaf(id) => *id == target,
            Node::Split { a, b, .. } => a.contains(target) || b.contains(target),
        }
    }

    pub fn first(&self) -> PaneId {
        match self {
            Node::Leaf(id) => *id,
            Node::Split { a, .. } => a.first(),
        }
    }

    pub fn is_leaf(&self) -> bool {
        matches!(self, Node::Leaf(_))
    }

    /// Replace the leaf `target` by a split holding `target` and `new`.
    pub fn split(&mut self, target: PaneId, new: PaneId, dir: Dir) -> bool {
        match self {
            Node::Leaf(id) if *id == target => {
                *self = Node::Split {
                    dir,
                    ratio: 0.5,
                    a: Box::new(Node::Leaf(target)),
                    b: Box::new(Node::Leaf(new)),
                };
                true
            }
            Node::Leaf(_) => false,
            Node::Split { a, b, .. } => a.split(target, new, dir) || b.split(target, new, dir),
        }
    }

    /// Remove `target`; its sibling takes over the freed space.
    /// Returns `None` when the tree becomes empty.
    pub fn remove(self, target: PaneId) -> Option<Node> {
        match self {
            Node::Leaf(id) => (id != target).then_some(Node::Leaf(id)),
            Node::Split { dir, ratio, a, b } => match (a.remove(target), b.remove(target)) {
                (Some(a), Some(b)) => Some(Node::Split {
                    dir,
                    ratio,
                    a: Box::new(a),
                    b: Box::new(b),
                }),
                (Some(n), None) | (None, Some(n)) => Some(n),
                (None, None) => None,
            },
        }
    }

    /// Move the divider of the closest enclosing split of direction `dir`.
    pub fn resize(&mut self, target: PaneId, dir: Dir, delta: f32) -> bool {
        match self {
            Node::Leaf(_) => false,
            Node::Split {
                dir: d,
                ratio,
                a,
                b,
            } => {
                if a.resize(target, dir, delta) || b.resize(target, dir, delta) {
                    return true;
                }
                if *d == dir && (a.contains(target) || b.contains(target)) {
                    *ratio = (*ratio + delta).clamp(0.1, 0.9);
                    true
                } else {
                    false
                }
            }
        }
    }
}

/// Find the pane adjacent to `from` in the given direction.
pub fn neighbor(rects: &[(PaneId, Rect)], from: PaneId, direction: Direction) -> Option<PaneId> {
    let f = rects.iter().find(|(id, _)| *id == from)?.1;
    let overlap = |a0: u16, a1: u16, b0: u16, b1: u16| a1.min(b1).saturating_sub(a0.max(b0));
    rects
        .iter()
        .filter(|(id, _)| *id != from)
        .filter_map(|(id, r)| {
            // (distance to the focused pane, shared edge length)
            let (dist, ov) = match direction {
                Direction::Left if r.right() <= f.x => (
                    f.x - r.right(),
                    overlap(r.y, r.bottom(), f.y, f.bottom()),
                ),
                Direction::Right if r.x >= f.right() => (
                    r.x - f.right(),
                    overlap(r.y, r.bottom(), f.y, f.bottom()),
                ),
                Direction::Up if r.bottom() <= f.y => (
                    f.y - r.bottom(),
                    overlap(r.x, r.right(), f.x, f.right()),
                ),
                Direction::Down if r.y >= f.bottom() => (
                    r.y - f.bottom(),
                    overlap(r.x, r.right(), f.x, f.right()),
                ),
                _ => return None,
            };
            (ov > 0).then_some((*id, dist, ov))
        })
        .min_by(|a, b| a.1.cmp(&b.1).then(b.2.cmp(&a.2)))
        .map(|(id, _, _)| id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> Node {
        // 1 | (2 over 3)
        let mut n = Node::Leaf(1);
        n.split(1, 2, Dir::Horizontal);
        n.split(2, 3, Dir::Vertical);
        n
    }

    #[test]
    fn layout_covers_area() {
        let mut out = vec![];
        tree().layout(Rect::new(0, 0, 100, 40), &mut out);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0], (1, Rect::new(0, 0, 50, 40)));
        assert_eq!(out[1], (2, Rect::new(50, 0, 50, 20)));
        assert_eq!(out[2], (3, Rect::new(50, 20, 50, 20)));
    }

    #[test]
    fn navigation() {
        let mut out = vec![];
        tree().layout(Rect::new(0, 0, 100, 40), &mut out);
        assert_eq!(neighbor(&out, 1, Direction::Right), Some(2));
        assert_eq!(neighbor(&out, 3, Direction::Left), Some(1));
        assert_eq!(neighbor(&out, 2, Direction::Down), Some(3));
        assert_eq!(neighbor(&out, 3, Direction::Up), Some(2));
        assert_eq!(neighbor(&out, 1, Direction::Left), None);
    }

    #[test]
    fn remove_collapses() {
        let n = tree().remove(2).unwrap();
        let mut out = vec![];
        n.layout(Rect::new(0, 0, 100, 40), &mut out);
        assert_eq!(out.len(), 2);
        assert_eq!(out[1], (3, Rect::new(50, 0, 50, 40)));
        assert!(Node::Leaf(1).remove(1).is_none());
    }

    #[test]
    fn resize_moves_divider() {
        let mut n = tree();
        assert!(n.resize(3, Dir::Horizontal, 0.1));
        let mut out = vec![];
        n.layout(Rect::new(0, 0, 100, 40), &mut out);
        assert_eq!(out[0].1.width, 60);
    }
}
