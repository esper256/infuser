//! A small Bevy simulation. The web shell owns input, rendering and the SDK.
use bevy::{ecs::system::RunSystemOnce, prelude::*};

#[derive(Resource)]
struct Run {
    stone: u32,
    leap: bool,
}

fn advance(mut run: ResMut<Run>) {
    run.stone += if run.leap { 2 } else { 1 };
    if matches!(run.stone, 2 | 5) {
        run.stone = 0;
    }
}

// A turn has no persistent state beyond the stone. The caller supplies the
// confirmed position, so restoring a checkpoint needs no extra Wasm API.
#[unsafe(no_mangle)]
pub extern "C" fn step(stone: u32, leap: bool) -> u32 {
    let mut world = World::new();
    world.insert_resource(Run { stone, leap });
    world.run_system_once(advance).unwrap();
    world.resource::<Run>().stone.min(7)
}
