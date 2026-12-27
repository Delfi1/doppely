//! Stage 6B: how tidy the corridors of a map look. The generator joins the rooms a few times and
//! keeps the corridors with the fewest flaws.

use super::*;

/// What the eye trips over in one map.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flaws {
    /// Walls of 1–3 cells between an outer and an inner corner: a corridor that shifts aside.
    pub steps: usize,
    /// The same at the wall of a room: a corridor that passes 1–2 cells before its door.
    pub stubs: usize,
    /// Places wider than one corridor: cells in corridor blocks of 4 × 4.
    pub lumps: usize,
    /// Corridor cells with another corridor behind 1–2 cells of nothing.
    pub slits: usize,
}

impl Flaws {
    /// To compare the corridors of one map; 0 is perfect.
    pub fn score(&self) -> usize {
        4 * (self.steps + self.stubs) + self.lumps + 2 * self.slits
    }
}

pub fn flaws(generated: &MapGenerator) -> Flaws {
    let code = |x: i32, y: i32| Cell::new_signed(x, y).map_or(0, |cell| generated.code(cell));
    let corridor = |x: i32, y: i32| code(x, y) == CORRIDOR_ID;
    let size = MAP_SIZE as i32;
    let mut flaws = Flaws::default();
    for turned in [false, true] {
        let at = |a: i32, b: i32| if turned { (b, a) } else { (a, b) };
        let is = |a: i32, b: i32| {
            let (x, y) = at(a, b);
            corridor(x, y)
        };
        for line in 0..=size {
            // Walls along `a` on the grid line before row `line`.
            let mut a = 0;
            while a < size {
                let wall = |a: i32| (is(a, line - 1) != is(a, line)).then(|| is(a, line));
                let Some(below) = wall(a) else {
                    a += 1;
                    continue;
                };
                let from = a;
                while a < size && wall(a) == Some(below) {
                    a += 1;
                }
                // Past an end the wall turns into the corridor (inner corner) or away from it.
                let inner = |past: i32| is(past, line - 1) && is(past, line);
                let (start, end) = (inner(from - 1), inner(a));
                if start == end || a - from > 3 {
                    continue;
                }
                let outer = if start { a } else { from - 1 };
                let (x, y) = at(outer, if below { line } else { line - 1 });
                if code(x, y) > CORRIDOR_ID {
                    flaws.stubs += usize::from(a - from < 3);
                } else {
                    flaws.steps += 1;
                }
            }
        }
        for b in 0..size {
            for a in 0..size {
                let slit = |gap: i32| {
                    let (first, last) = (at(a + 1, b), at(a + gap, b));
                    is(a, b)
                        && is(a + gap + 1, b)
                        && code(first.0, first.1) == 0
                        && code(last.0, last.1) == 0
                };
                flaws.slits += usize::from(slit(1) || slit(2));
            }
        }
    }
    for cell in Cell::all() {
        let (x, y) = (cell.x as i32, cell.y as i32);
        let block = |bx: i32, by: i32| {
            (bx..bx + 4).all(|x| {
                (by..by + 4).all(|y| {
                    corridor(x, y)
                        && !generated
                            .protected
                            .iter()
                            .any(|area| area.contains(Cell::new(x as usize, y as usize).unwrap()))
                })
            })
        };
        flaws.lumps += usize::from((x - 3..=x).any(|bx| (y - 3..=y).any(|by| block(bx, by))));
    }
    flaws
}
