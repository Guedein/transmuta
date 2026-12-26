//! How a client draws the shots of the rings and amulets. The game tells a client where a shot is
//! only twice a second, and in between lets it fall like a snowball, which these never do: each
//! correction looked like a bounce. The server tells the clients once how the shot leaves, and
//! they draw it on that line.

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

use mod_api::*;

use super::{ConsoleLevel, NS, log_later, pull};

/// The most shots a client remembers.
const MOST: usize = 256;
/// Full light, as a shot shines by itself (`LightTexture.FULL_BRIGHT`).
const BRIGHT: u32 = 0x00F0_00F0;

/// A shot left: where from and how fast. `steady` when it keeps its speed.
#[derive(PayloadCodec)]
pub struct Launch {
    entity: i32,
    from: Vec<f64>,
    speed: Vec<f64>,
    steady: bool,
}

struct Path {
    from: [f64; 3],
    speed: [f64; 3],
    steady: bool,
}

static SEND: OnceLock<ToClient<Launch>> = OnceLock::new();
static PATHS: Mutex<BTreeMap<u32, Path>> = Mutex::new(BTreeMap::new());

pub fn set_token(token: ToClient<Launch>) {
    let _ = SEND.set(token);
}

pub fn announce(
    host: &mut dyn ServerHost,
    entity: EntityRef,
    from: [f64; 3],
    speed: [f64; 3],
    steady: bool,
) {
    let launch = Launch {
        entity: entity.id().cast_signed(),
        from: from.to_vec(),
        speed: speed.to_vec(),
        steady,
    };
    let sent = SEND.get().map(|token| token.send_to_all(host, &launch));
    if let Some(Err(error)) = sent {
        log_later(
            ConsoleLevel::Warn,
            format!("a shot was not announced: {error:?}"),
        );
    }
}

pub fn receive(launch: Launch) -> Result<(), String> {
    let three = |v: Vec<f64>| {
        <[f64; 3]>::try_from(v)
            .ok()
            .filter(|v| v.iter().all(|v| v.is_finite()))
            .ok_or("a shot without a place")
    };
    let path = Path {
        from: three(launch.from)?,
        speed: three(launch.speed)?,
        steady: launch.steady,
    };
    let mut paths = PATHS.lock().map_err(|e| e.to_string())?;
    paths.insert(launch.entity.cast_unsigned(), path);
    if paths.len() > MOST {
        paths.pop_first();
    }
    Ok(())
}

pub fn forget_paths() {
    if let Ok(mut paths) = PATHS.lock() {
        paths.clear();
    }
}

/// Draws a shot on its line, facing the camera as thrown items do. Any other entity, and a shot
/// whose start is not known, is left to the game.
pub fn draw(host: &dyn ClientHost, event: &mut RenderNonLivingPreEvent<'_>) -> Flow {
    let Some(name) = event
        .kind
        .strip_prefix(NS)
        .and_then(|kind| kind.strip_prefix(':'))
        .and_then(|kind| kind.strip_suffix("_projectile"))
    else {
        return Flow::Continue;
    };
    let at = {
        let Ok(paths) = PATHS.lock() else {
            return Flow::Continue;
        };
        let Some(path) = paths.get(&event.entity.id) else {
            return Flow::Continue;
        };
        // The game draws an entity between its last two places.
        let ticks = f64::from(event.entity.age) - 1.0;
        pull::along(path.from, path.speed, path.steady, ticks)
    };
    // Too close to the eyes yet.
    if event.entity.age < 2.0 {
        return Flow::Cancel;
    }
    let (Some(camera), Some(place), Some(item)) = (
        host.camera(),
        event.draw.entity_transform(),
        super::item_key(host, &format!("{NS}:{name}_orb")),
    ) else {
        return Flow::Continue;
    };
    let origin = place.position_at(event.entity.partial);
    let draw = &mut *event.draw;
    draw.push();
    draw.translate(std::array::from_fn(|i| (at[i] - origin[i]) as f32));
    draw.rotate_about([0.0, 1.0, 0.0], 180.0 - camera.yaw, [0.0; 3]);
    draw.rotate_about([1.0, 0.0, 0.0], -camera.pitch, [0.0; 3]);
    draw.set_light(BRIGHT);
    let drawn = draw.item(&ItemStack::of(item), ItemDisplayContext::Ground, None, 0);
    draw.pop();
    if drawn { Flow::Cancel } else { Flow::Continue }
}
