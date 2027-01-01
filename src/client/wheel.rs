//! Stage 7: the menu of gestures. Q held opens it, the mouse picks while the view stays where it
//! is, letting go shows the gesture. Walking goes on.

use bevy::input::mouse::AccumulatedMouseMotion;
use doppely::day::Stance;
use doppely::gesture::{GestureKind, GestureRequest, may_gesture};
use doppely::work::Hands;

use super::characters::Own;
use super::play::{Play, View};
use super::*;

/// Mouse travel in pixels: below `DEAD` nothing is picked, below `DIGITS` a digit of the inner
/// ring, beyond it a sign of the outer one. The pointer goes no further than `LIMIT`.
const DEAD: f32 = 35.0;
const DIGITS: f32 = 95.0;
const LIMIT: f32 = 160.0;
/// The player does not see the own body: the name of the gesture stays on screen this long.
const NAMED: f32 = 1.2;

#[derive(Resource, Default)]
pub struct Wheel {
    pub open: bool,
    pointer: Vec2,
    /// What was just shown and for how long still.
    shown: Option<(GestureKind, f32)>,
}

/// For the UI. `pick` is an index into `labels`, -1 in the middle; `shown` is "" most of the time.
#[react_event(name = "wheel.state")]
#[derive(Clone, PartialEq, Default)]
pub struct WheelState {
    pub open: bool,
    /// Of the signs on the outer ring first, then of the digits on the inner one.
    pub labels: Vec<String>,
    pub signs: u32,
    pub x: i32,
    pub y: i32,
    pub pick: i32,
    pub shown: String,
    pub preview_enabled: bool,
}

/// What lies under the pointer: both rings start at the top and go clockwise.
pub fn picked(pointer: Vec2) -> Option<GestureKind> {
    let far = pointer.length();
    if far < DEAD {
        return None;
    }
    let turn = (f32::atan2(pointer.x, -pointer.y) / std::f32::consts::TAU).rem_euclid(1.0);
    let ring = if far < DIGITS {
        &GestureKind::ALL[GestureKind::SIGNS..]
    } else {
        &GestureKind::ALL[..GestureKind::SIGNS]
    };
    let sector = (turn * ring.len() as f32 + 0.5) as usize % ring.len();
    Some(ring[sector])
}

type Links<'w, 's> = Query<'w, 's, &'static mut MessageSender<GestureRequest>, ActiveClient>;

pub fn turn(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<AccumulatedMouseMotion>,
    time: Res<Time>,
    play: Res<Play>,
    graphics: Option<Res<super::graphics::GraphicsSettings>>,
    film: Option<Res<film::Film>>,
    body: Query<(&Hands, &Stance), Own>,
    mut wheel: ResMut<Wheel>,
    mut links: Links,
    events: ReactEvents,
    mut sent: Local<WheelState>,
) {
    let able = play.view == View::Body
        // The hidden window of a film leaves the mouse alone.
        && (play.captured || film.is_some())
        && (body.single()).is_ok_and(|(hands, stance)| may_gesture(*hands, *stance));
    if let Some((_, left)) = &mut wheel.shown {
        *left -= time.delta_secs();
    }
    wheel.shown = wheel.shown.filter(|&(_, left)| left > 0.0);
    if !able || keys.just_pressed(KeyCode::Escape) {
        wheel.open = false;
    } else if !wheel.open && keys.just_pressed(KeyCode::KeyQ) {
        (wheel.open, wheel.pointer) = (true, Vec2::ZERO);
    } else if wheel.open && keys.pressed(KeyCode::KeyQ) {
        wheel.pointer = (wheel.pointer + mouse.delta).clamp_length_max(LIMIT);
    } else if wheel.open {
        wheel.open = false;
        if let Some(kind) = picked(wheel.pointer) {
            for mut link in &mut links {
                link.send::<LobbyChannel>(GestureRequest(kind));
            }
            wheel.shown = Some((kind, NAMED));
        }
    }
    let pick = picked(wheel.pointer).filter(|_| wheel.open);
    let state = WheelState {
        open: wheel.open,
        preview_enabled: graphics.as_ref().is_none_or(|s| s.gesture_preview),
        labels: (GestureKind::ALL.iter())
            .map(|kind| kind.name().into())
            .collect(),
        signs: GestureKind::SIGNS as u32,
        x: if wheel.open {
            wheel.pointer.x as i32
        } else {
            0
        },
        y: if wheel.open {
            wheel.pointer.y as i32
        } else {
            0
        },
        pick: pick.map_or(-1, |kind| {
            GestureKind::ALL
                .iter()
                .position(|&k| k == kind)
                .unwrap_or(0) as i32
        }),
        shown: wheel
            .shown
            .map_or(String::new(), |(kind, _)| kind.name().into()),
    };
    if *sent != state {
        events.send(&state);
        *sent = state;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sectors_of_both_rings_start_at_the_top() {
        use GestureKind::*;
        assert_eq!(picked(Vec2::ZERO), None);
        assert_eq!(picked(Vec2::new(0.0, -34.0)), None);
        // Screen coordinates: y grows downwards.
        assert_eq!(picked(Vec2::new(0.0, -60.0)), Some(One));
        assert_eq!(picked(Vec2::new(0.0, -130.0)), Some(Point));
        assert_eq!(picked(Vec2::new(-5.0, -130.0)), Some(Point));
        for (ring, far) in [
            (0..GestureKind::SIGNS, 130.0),
            (GestureKind::SIGNS..14, 60.0),
        ] {
            for (i, kind) in GestureKind::ALL[ring.clone()].iter().enumerate() {
                let turn = i as f32 / ring.len() as f32 * std::f32::consts::TAU;
                let pointer = Vec2::new(turn.sin(), -turn.cos()) * far;
                assert_eq!(picked(pointer), Some(*kind), "{pointer}");
            }
        }
    }
}
