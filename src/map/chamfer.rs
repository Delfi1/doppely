//! Cut corners (stage 6B): where an ordinary corridor simply turns, a wall at 45° closes the
//! outer corner, so one walks past it instead of into it.
//!
//! Like everything in the world, a chamfer follows from the map alone: server and clients find
//! the same ones and nothing is sent. Crossings, joints, dead ends, wider places and turns with a
//! door or a mock door beside them stay square.

use super::passage::ORDINARY_CORRIDOR_WIDTH;
use super::{Cell, MM_PER_CELL, MapDescription, ZoneKind, code};

/// The wall cuts this much off both outer walls, measured on their grid lines.
pub const CHAMFER_MM: i64 = 2100;

/// A solid corner: the triangle between the outer corner of a turn and the points
/// [`CHAMFER_MM`] along both outer walls.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Chamfer {
    /// The outer corner in millimetres.
    pub x: u32,
    pub y: u32,
    /// Where the corridor lies: ±1 along map x and y.
    pub inward: [i8; 2],
}

impl Chamfer {
    /// How far a point is into the corridor: the two distances from the outer walls.
    fn depth(&self, x: i64, y: i64) -> (i64, i64) {
        (
            (x - self.x as i64) * self.inward[0] as i64,
            (y - self.y as i64) * self.inward[1] as i64,
        )
    }

    /// Whether a point is within `radius` of the solid corner, on the corridor's side.
    pub fn touches(&self, x: i64, y: i64, radius: i64) -> bool {
        let (a, b) = self.depth(x, y);
        // Distance to the slanted face: (a + b − CHAMFER) / √2.
        let over = a + b - CHAMFER_MM;
        a >= 0
            && b >= 0
            && a.max(b) < CHAMFER_MM + radius
            && (over <= 0 || over * over < 2 * radius * radius)
    }

    /// The cells whose centre is behind the slanted wall or in it.
    pub fn cells(&self) -> [Cell; 3] {
        let mm = MM_PER_CELL as i64;
        let cell = |i: i64, j: i64| {
            let along = |corner: u32, inward: i8, steps: i64| {
                ((corner as i64 + inward as i64 * (steps * mm + mm / 2)) / mm) as usize
            };
            Cell::new(
                along(self.x, self.inward[0], i),
                along(self.y, self.inward[1], j),
            )
            .expect("a chamfer lies on the map")
        };
        [cell(0, 0), cell(1, 0), cell(0, 1)]
    }
}

/// Every chamfer of a map, in map order.
pub fn chamfers(map: &MapDescription) -> Vec<Chamfer> {
    let span = ORDINARY_CORRIDOR_WIDTH as i32;
    let at = |x: i32, y: i32| Cell::new_signed(x, y);
    let corridor = |x: i32, y: i32| at(x, y).is_some_and(|c| map.cell(c) == code::CORRIDOR);
    let ordinary = |x: i32, y: i32| {
        corridor(x, y)
            && !map.zones.iter().any(|zone| {
                matches!(zone.kind, ZoneKind::MainCorridor | ZoneKind::Vestibule)
                    && at(x, y).is_some_and(|c| zone.rect.contains(c))
            })
    };
    // Both cells at every door and mock door.
    let mut at_doors = Vec::new();
    for door in &map.doors {
        let cells = map
            .room(door.room)
            .and_then(|room| door.inside_cells(room.rect));
        at_doors.extend(
            cells
                .into_iter()
                .flatten()
                .filter_map(|c| c.neighbor(door.side)),
        );
    }
    for (cell, side) in map
        .mock_doors
        .iter()
        .flat_map(|m| m.segment.edges().flatten())
    {
        at_doors.extend([Some(cell), cell.neighbor(side)].into_iter().flatten());
    }
    let mut out = Vec::new();
    for cell in Cell::all() {
        let (x, y) = (cell.x as i32, cell.y as i32);
        if !corridor(x, y) {
            continue;
        }
        for (sx, sy) in [(1, 1), (-1, 1), (1, -1), (-1, -1)] {
            // `(i, j)` counts cells from the outer corner along both outer walls.
            let place = |i: i32, j: i32| (x + i * sx, y + j * sy);
            let is = |i: i32, j: i32| {
                let (x, y) = place(i, j);
                corridor(x, y)
            };
            if is(-1, 0) || is(0, -1) || !is(span, 0) || !is(0, span) || is(span, span) {
                continue;
            }
            let walls = (-1..=span).all(|k| !is(-1, k) && !is(k, -1));
            let arms = (0..span).all(|k| is(span, k) && is(k, span));
            let turn = (0..span).all(|i| {
                (0..span).all(|j| {
                    let (x, y) = place(i, j);
                    ordinary(x, y) && at(x, y).is_some_and(|c| !at_doors.contains(&c))
                })
            });
            if walls && arms && turn {
                let mm = MM_PER_CELL;
                out.push(Chamfer {
                    x: (cell.x as u32 + u32::from(sx < 0)) * mm,
                    y: (cell.y as u32 + u32::from(sy < 0)) * mm,
                    inward: [sx as i8, sy as i8],
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::tests::sample;
    use super::super::{Axis, GridSegment, MockDoor, MockDoorKind};
    use super::*;

    /// Corridor three cells wide that turns at cell (45, 20): down and to the right.
    fn turn() -> MapDescription {
        let mut map = sample();
        for (x, y) in (45..48)
            .flat_map(|x| (20..30).map(move |y| (x, y)))
            .chain((48..55).flat_map(|x| (20..23).map(move |y| (x, y))))
        {
            map.grid[Cell::new(x, y).unwrap().generator_index()] = code::CORRIDOR;
        }
        map
    }

    #[test]
    fn only_simple_turns_are_cut() {
        assert_eq!(chamfers(&sample()), []);
        let map = turn();
        let cut = Chamfer {
            x: 45_000,
            y: 20_000,
            inward: [1, 1],
        };
        assert_eq!(chamfers(&map), [cut]);
        let cells = [(45, 20), (46, 20), (45, 21)].map(|(x, y)| Cell::new(x, y).unwrap());
        assert_eq!(cut.cells(), cells);
        // The cells' middles are closed, the ones beside them stay free.
        assert!(cells.iter().all(|c| cut.touches(
            c.x as i64 * 1000 + 500,
            c.y as i64 * 1000 + 500,
            0
        )));
        for (x, y) in [(47, 20), (46, 21), (45, 22)] {
            assert!(!cut.touches(x * 1000 + 500, y * 1000 + 500, 350));
        }

        // A crossing, a dead end and a mock door beside the turn keep it square.
        let mut crossing = map.clone();
        crossing.grid[Cell::new(44, 21).unwrap().generator_index()] = code::CORRIDOR;
        let mut end = map.clone();
        for y in 23..30 {
            end.grid[Cell::new(46, y).unwrap().generator_index()] = code::VOID;
        }
        let mut door = map.clone();
        door.mock_doors.push(MockDoor {
            kind: MockDoorKind::ToiletDoor,
            segment: GridSegment {
                axis: Axis::X,
                line: 20,
                from: 47,
                to: 48,
            },
        });
        for other in [crossing, end, door] {
            assert_eq!(chamfers(&other), []);
        }
    }

    #[test]
    fn a_turned_map_turns_its_corner() {
        let mut map = turn();
        // Mirror the grid along both axes.
        map.grid.reverse();
        map.zones.clear();
        map.doors.clear();
        map.mock_doors.clear();
        let found = chamfers(&map);
        let [cut] = found[..] else {
            panic!("{found:?}");
        };
        assert_eq!((cut.x, cut.y, cut.inward), (19_000, 44_000, [-1, -1]));
        assert_eq!(
            cut.cells(),
            [(18, 43), (17, 43), (18, 42)].map(|(x, y)| Cell::new(x, y).unwrap())
        );
    }
}
