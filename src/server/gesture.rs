//! Stage 7: who shows which gesture, see [`doppely::gesture`]. The server alone puts it on a
//! body and takes it off.

use std::collections::HashMap;

use doppely::character::{Character, Intent};
use doppely::day::Stance;
use doppely::gesture::{Gesture, GestureKind, GestureRequest, REPEAT_TICKS, may_gesture};
use doppely::work::{Acts, Hands};
use leafwing_input_manager::prelude::ActionState;

use super::characters::{Owner, TickSystems};
use super::*;

pub struct GesturePlugin;

impl Plugin for GesturePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, ask)
            .add_systems(FixedUpdate, stop.after(TickSystems::Act));
    }
}

/// Tick of the last gesture of a body, for the pause between two.
#[derive(Component)]
struct Asked(u32);

type Asking = (
    Entity,
    &'static ControlledBy,
    &'static Owner,
    &'static Hands,
    &'static Stance,
    Option<&'static Asked>,
);

/// A request counts for the body of the connection it came from, and no other.
fn ask(
    timeline: Res<LocalTimeline>,
    work: Res<work::Work>,
    mut links: Query<(Entity, &mut MessageReceiver<GestureRequest>), With<ClientOf>>,
    bodies: Query<Asking, With<Character>>,
    mut commands: Commands,
) {
    let tick = timeline.tick().0;
    for (link, mut receiver) in &mut links {
        let body = bodies.iter().find(|body| body.1.owner == link);
        let mut last = body.and_then(|body| body.5).map(|asked| asked.0);
        for GestureRequest(kind) in receiver.receive() {
            let Some((entity, _, owner, hands, stance, _)) = body else {
                continue;
            };
            let free = may_gesture(*hands, *stance) && !work.refuelling(owner.0);
            if !free || soon(last, tick) {
                continue;
            }
            last = Some(tick);
            commands
                .entity(entity)
                .insert((Gesture { kind, begun: tick }, Asked(tick)));
        }
    }
}

/// Shows a gesture of a body without a player.
pub fn show(commands: &mut Commands, body: Entity, kind: GestureKind, tick: u32) {
    let shown = Gesture { kind, begun: tick };
    commands.entity(body).insert((shown, Asked(tick)));
}

/// A request that comes too soon after the last gesture is dropped, not queued.
fn soon(last: Option<u32>, tick: u32) -> bool {
    last.is_some_and(|last| tick.wrapping_sub(last) < REPEAT_TICKS)
}

type Showing = (
    Entity,
    &'static Owner,
    &'static ActionState<PlayerAction>,
    &'static Hands,
    &'static Stance,
    Option<&'static Gesture>,
);

/// A gesture ends after its time, when the hands get something else to do, or at once when the
/// player presses E, G or Tab. Walking goes on as it was.
fn stop(
    timeline: Res<LocalTimeline>,
    work: Res<work::Work>,
    bodies: Query<Showing, With<Character>>,
    mut down: Local<HashMap<Entity, Acts>>,
    mut commands: Commands,
) {
    let tick = timeline.tick().0;
    for (entity, owner, input, hands, stance, gesture) in &bodies {
        let acts = Intent::read(input).acts;
        let pressed = acts.since(down.insert(entity, acts).unwrap_or_default());
        let Some(gesture) = gesture else {
            continue;
        };
        let free = may_gesture(*hands, *stance) && !work.refuelling(owner.0);
        if !free || over(*gesture, tick, pressed) {
            commands.entity(entity).remove::<Gesture>();
        }
    }
}

fn over(gesture: Gesture, tick: u32, pressed: Acts) -> bool {
    tick.wrapping_sub(gesture.begun) >= gesture.kind.ticks()
        || [Acts::INTERACT, Acts::DROP, Acts::SCREEN]
            .into_iter()
            .any(|key| pressed.has(key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use doppely::gesture::GestureKind;

    #[test]
    fn a_stream_of_requests_is_thinned_out() {
        let (mut last, mut passed) = (None, 0);
        // Three seconds, the ticks go over the end of their range.
        for tick in (0..180).map(|t| u32::MAX.wrapping_sub(50).wrapping_add(t)) {
            if !soon(last, tick) {
                last = Some(tick);
                passed += 1;
            }
        }
        assert_eq!(passed, 180u32.div_ceil(REPEAT_TICKS));
    }

    #[test]
    fn a_gesture_ends_by_itself_or_by_a_key_of_the_hands() {
        for kind in GestureKind::ALL {
            let gesture = Gesture { kind, begun: 100 };
            let last = 100 + kind.ticks() - 1;
            assert!(!over(gesture, 100, Acts::default()) && !over(gesture, last, Acts::default()));
            assert!(over(gesture, last + 1, Acts::default()));
            for key in [Acts::INTERACT, Acts::DROP, Acts::SCREEN] {
                assert!(over(gesture, 101, key), "{kind:?}");
            }
            // Choosing another slot is none of its business.
            assert!(!over(gesture, 101, Acts::SLOT[1]));
        }
    }
}
