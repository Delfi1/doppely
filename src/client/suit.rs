//! Stage 7: noting somebody's number. F takes the number off the back under the sight into the
//! device on the arm. It stays in this window: one number, the newest, until the match ends.

use avian3d::prelude::{Position, Rotation};
use doppely::character::{self, HEIGHT, RADIUS};
use doppely::map::world::{WorldDescription, world_point};
use doppely::suit::{NOTE_REACH, Suit};
use doppely::work::ray_box;

use super::characters::{Others, Own, Wish};
use super::play::{Play, View};
use super::scene::SceneSource;
use super::*;

/// The noted number, "" without one.
#[derive(Resource, Default)]
pub struct Noted(pub String);

/// A back is read from behind: no further to the side than this cosine.
const BEHIND: f32 = -0.25;

type Walls = Vec<(Vec3, Vec3)>;

fn walls(world: &WorldDescription) -> Walls {
    (world.pieces.iter())
        .map(|piece| {
            let r = piece.footprint();
            (
                world_point(r.x0, piece.bottom as i64, r.y0),
                world_point(r.x1, piece.top as i64, r.y1),
            )
        })
        .collect()
}

/// The number of the nearest body under the sight, if its back is in view within reach.
fn read<'a>(
    eye: Vec3,
    way: Vec3,
    bodies: impl Iterator<Item = (Vec3, Quat, &'a Suit)>,
    walls: &[(Vec3, Vec3)],
) -> Option<&'a Suit> {
    let half = Vec3::new(RADIUS, HEIGHT / 2.0, RADIUS);
    let (t, at, rotation, suit) = bodies
        .filter_map(|(at, rotation, suit)| {
            let t = ray_box(eye, way, at - half, at + half)?;
            Some((t, at, rotation, suit))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))?;
    let apart = (eye - at).with_y(0.0);
    let forward = (rotation * Vec3::NEG_Z).with_y(0.0).normalize_or_zero();
    let hidden =
        (walls.iter()).any(|&(min, max)| ray_box(eye, way, min, max).is_some_and(|wall| wall < t));
    (apart.length() <= NOTE_REACH && apart.normalize_or_zero().dot(forward) < BEHIND && !hidden)
        .then_some(suit)
}

pub fn note(
    keys: Res<ButtonInput<KeyCode>>,
    play: Res<Play>,
    wish: Res<Wish>,
    source: Res<SceneSource>,
    own: Query<&Position, Own>,
    others: Query<(&Position, &Rotation, &Suit), Others>,
    mut noted: ResMut<Noted>,
    mut map: Local<(Option<u32>, Walls)>,
) {
    let Ok(position) = own.single() else {
        // The next match starts with nothing noted.
        noted.0.clear();
        return;
    };
    let generation = source.key.map(|key| key.0);
    if map.0 != generation {
        *map = (
            generation,
            source.world.as_ref().map(walls).unwrap_or_default(),
        );
    }
    if play.view != View::Body || !play.captured || !keys.just_pressed(KeyCode::KeyF) {
        return;
    }
    let eye = character::eye(position.0);
    let way = character::look_rotation(wish.0.yaw, wish.0.pitch) * Vec3::NEG_Z;
    let bodies = others.iter().map(|(at, turn, suit)| (at.0, turn.0, suit));
    if let Some(suit) = read(eye, way, bodies, &map.1) {
        noted.0.clone_from(&suit.serial);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_is_read_off_a_near_back_only() {
        let suit = |serial: &str| Suit {
            serial: serial.into(),
            colour: 0,
        };
        let (near, far) = (suit("#AAAAAAA"), suit("#BBBBBBB"));
        let eye = Vec3::new(0.0, 1.6, 0.0);
        // Looking along -Z at somebody who looks that way too: their back.
        let way = Vec3::new(0.0, -0.1, -1.0).normalize();
        let at = |z: f32| Vec3::new(0.0, 0.93, z);
        let ahead = Quat::IDENTITY;
        let towards = Quat::from_rotation_y(std::f32::consts::PI);
        let back = |z, turn| read(eye, way, [(at(z), turn, &near)].into_iter(), &[]);
        assert_eq!(back(-3.0, ahead), Some(&near));
        assert_eq!(back(-3.0, towards), None, "a face");
        assert_eq!(back(-3.0, Quat::from_rotation_y(1.55)), None, "a side");
        assert_eq!(back(-7.0, ahead), None, "too far");
        let two = [(at(-4.0), ahead, &far), (at(-2.0), towards, &near)];
        assert_eq!(read(eye, way, two.into_iter(), &[]), None, "one in front");
        let wall = [(Vec3::new(-2.0, 0.0, -1.6), Vec3::new(2.0, 3.0, -1.5))];
        let one = [(at(-3.0), ahead, &near)];
        assert_eq!(read(eye, way, one.into_iter(), &wall), None, "a wall");
    }
}
