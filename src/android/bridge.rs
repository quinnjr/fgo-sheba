//! JNI function exports for Android integration
//!
//! These functions are called from Kotlin via JNI to interact with
//! the Rust automation core.

use jni::objects::{JByteArray, JClass, JString};
use jni::sys::{jboolean, jint, jlong, JNI_FALSE, JNI_TRUE};
use jni::{Env, EnvUnowned, Outcome};

use crate::config::Settings;
use crate::{get_sheba, init_sheba, ShebaAction};

/// Run `f` against the JNI environment of a native call, logging any JNI error
/// (or panic inside `f`) with `context` and returning `None` in that case.
fn with_env_logged<'local, T>(
    env: &mut EnvUnowned<'local>,
    context: &str,
    f: impl FnOnce(&mut Env<'local>) -> jni::errors::Result<T>,
) -> Option<T> {
    match env.with_env(f).into_outcome() {
        Outcome::Ok(value) => Some(value),
        Outcome::Err(e) => {
            log::error!("{}: {}", context, e);
            None
        }
        Outcome::Panic(_) => {
            log::error!("{}: panicked", context);
            None
        }
    }
}

/// Create a Java string, logging and returning `null` on failure.
fn new_jstring<'local>(env: &mut EnvUnowned<'local>, value: &str) -> JString<'local> {
    with_env_logged(env, "Failed to create Java string", |env| {
        env.new_string(value)
    })
    .unwrap_or_default()
}

/// Initialize the Sheba automation engine
///
/// Called once when the Android service starts.
#[no_mangle]
pub extern "system" fn Java_io_sheba_ShebaCore_init<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    config_json: JString<'local>,
) -> jboolean {
    // Initialize Android logger
    #[cfg(target_os = "android")]
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Debug)
            .with_tag("Sheba"),
    );

    log::info!("Initializing Sheba automation engine");

    // Parse configuration
    let settings = if config_json.is_null() {
        Settings::default()
    } else {
        match with_env_logged(&mut env, "Failed to get config string", |env| {
            config_json.try_to_string(env)
        }) {
            Some(config) => serde_json::from_str(&config).unwrap_or_else(|e| {
                log::warn!("Invalid config, using the defaults: {}", e);
                Settings::default()
            }),
            None => Settings::default(),
        }
    };

    init_sheba(settings);
    log::info!("Sheba initialized successfully");

    JNI_TRUE
}

/// Process a screen frame and get the next action
///
/// Returns an action code that the Android side interprets.
#[no_mangle]
pub extern "system" fn Java_io_sheba_ShebaCore_processFrame<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    frame_data: JByteArray<'local>,
    width: jint,
    height: jint,
) -> jlong {
    let Some(sheba) = get_sheba() else {
        log::error!("Sheba not initialized");
        return 0;
    };

    // Get frame data from Java byte array
    let Some(frame_bytes) = with_env_logged(&mut env, "Failed to convert frame data", |env| {
        env.convert_byte_array(&frame_data)
    }) else {
        return 0;
    };

    // Process the frame
    let mut sheba = match sheba.lock() {
        Ok(s) => s,
        Err(e) => {
            log::error!("Failed to lock Sheba: {}", e);
            return 0;
        }
    };

    let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height)) else {
        log::error!("Invalid frame size: {}x{}", width, height);
        return 0;
    };
    let action = sheba.process_frame(&frame_bytes, width, height);

    // Encode action as a long for efficient JNI transfer
    encode_action(&action)
}

/// Get the current game state as JSON
#[no_mangle]
pub extern "system" fn Java_io_sheba_ShebaCore_getGameState<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
) -> JString<'local> {
    let Some(sheba) = get_sheba() else {
        return new_jstring(&mut env, "{}");
    };

    let sheba = match sheba.lock() {
        Ok(s) => s,
        Err(_) => return new_jstring(&mut env, "{}"),
    };

    let state_json = serde_json::to_string(&sheba.game_state).unwrap_or_else(|_| "{}".to_string());

    new_jstring(&mut env, &state_json)
}

/// Update settings
#[no_mangle]
pub extern "system" fn Java_io_sheba_ShebaCore_updateSettings<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    settings_json: JString<'local>,
) -> jboolean {
    let Some(sheba) = get_sheba() else {
        return JNI_FALSE;
    };

    let Some(settings_str) = with_env_logged(&mut env, "Failed to get settings string", |env| {
        settings_json.try_to_string(env)
    }) else {
        return JNI_FALSE;
    };

    let settings: Settings = match serde_json::from_str(&settings_str) {
        Ok(s) => s,
        Err(e) => {
            log::error!("Failed to parse settings: {}", e);
            return JNI_FALSE;
        }
    };

    let mut sheba = match sheba.lock() {
        Ok(s) => s,
        Err(_) => return JNI_FALSE,
    };

    sheba.settings = settings;
    JNI_TRUE
}

/// Pause/resume automation
#[no_mangle]
pub extern "system" fn Java_io_sheba_ShebaCore_setPaused<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    paused: jboolean,
) {
    let Some(sheba) = get_sheba() else {
        return;
    };

    let mut sheba = match sheba.lock() {
        Ok(s) => s,
        Err(_) => return,
    };

    if paused {
        sheba.game_state.pause();
    } else {
        sheba.game_state.resume();
    }
}

/// Get the action type from an encoded action
#[no_mangle]
pub extern "system" fn Java_io_sheba_ShebaCore_getActionType<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    action_code: jlong,
) -> jint {
    ((action_code >> 56) & 0xFF) as jint
}

/// Get action X coordinate
#[no_mangle]
pub extern "system" fn Java_io_sheba_ShebaCore_getActionX<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    action_code: jlong,
) -> jint {
    ((action_code >> 32) & 0xFFFFFF) as jint
}

/// Get action Y coordinate
#[no_mangle]
pub extern "system" fn Java_io_sheba_ShebaCore_getActionY<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    action_code: jlong,
) -> jint {
    ((action_code >> 8) & 0xFFFFFF) as jint
}

/// Get action data (duration, index, etc.)
#[no_mangle]
pub extern "system" fn Java_io_sheba_ShebaCore_getActionData<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    action_code: jlong,
) -> jint {
    (action_code & 0xFF) as jint
}

/// Encode a ShebaAction into a long for efficient JNI transfer
///
/// Format (64 bits):
/// - Bits 56-63: Action type (8 bits)
/// - Bits 32-55: X coordinate or param1 (24 bits)
/// - Bits 8-31: Y coordinate or param2 (24 bits)
/// - Bits 0-7: Extra data (8 bits)
///
/// Swipes need five values: start x, start y, end x and end y take 12 bits each
/// from bit 55 down, and bits 0-7 hold the duration in units of 10 ms.
fn encode_action(action: &ShebaAction) -> jlong {
    match action {
        ShebaAction::None => 0,

        ShebaAction::Tap { x, y } => {
            let action_type: i64 = 1;
            (action_type << 56) | ((*x as i64 & 0xFFFFFF) << 32) | ((*y as i64 & 0xFFFFFF) << 8)
        }

        ShebaAction::Swipe {
            start_x,
            start_y,
            end_x,
            end_y,
            duration_ms,
        } => {
            let action_type: i64 = 2;
            let coord = |value: &i32| i64::from((*value).clamp(0, 0xFFF));
            (action_type << 56)
                | (coord(start_x) << 44)
                | (coord(start_y) << 32)
                | (coord(end_x) << 20)
                | (coord(end_y) << 8)
                | i64::from((duration_ms / 10).clamp(1, 0xFF))
        }

        ShebaAction::Wait { duration_ms } => {
            let action_type: i64 = 3;
            (action_type << 56) | (*duration_ms as i64)
        }

        ShebaAction::SelectCards { card_indices } => {
            let action_type: i64 = 4;
            // Encode up to 3 card indices, 255 where there is none
            let c0 = card_indices.first().copied().unwrap_or(255) as i64;
            let c1 = card_indices.get(1).copied().unwrap_or(255) as i64;
            let c2 = card_indices.get(2).copied().unwrap_or(255) as i64;
            (action_type << 56) | (c0 << 16) | (c1 << 8) | c2
        }

        ShebaAction::UseSkill {
            servant_idx,
            skill_idx,
            target,
        } => {
            let action_type: i64 = 5;
            let t = target.unwrap_or(255) as i64;
            (action_type << 56) | ((*servant_idx as i64) << 16) | ((*skill_idx as i64) << 8) | t
        }

        ShebaAction::UseNP { servant_idx } => {
            let action_type: i64 = 6;
            (action_type << 56) | (*servant_idx as i64)
        }

        ShebaAction::TargetEnemy { enemy_idx } => {
            let action_type: i64 = 7;
            (action_type << 56) | (*enemy_idx as i64)
        }

        ShebaAction::TapAttack => {
            let action_type: i64 = 8;
            action_type << 56
        }

        ShebaAction::UseMasterSkill { skill_idx, target } => {
            let action_type: i64 = 9;
            let t = target.unwrap_or(255) as i64;
            (action_type << 56) | ((*skill_idx as i64) << 8) | t
        }
    }
}

/// Action type constants (must match Kotlin side)
pub mod action_types {
    pub const NONE: i32 = 0;
    pub const TAP: i32 = 1;
    pub const SWIPE: i32 = 2;
    pub const WAIT: i32 = 3;
    pub const SELECT_CARDS: i32 = 4;
    pub const USE_SKILL: i32 = 5;
    pub const USE_NP: i32 = 6;
    pub const TARGET_ENEMY: i32 = 7;
    pub const TAP_ATTACK: i32 = 8;
    pub const USE_MASTER_SKILL: i32 = 9;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_missing_cards_are_not_card_zero() {
        let code = encode_action(&ShebaAction::SelectCards {
            card_indices: vec![4, 6],
        });
        assert_eq!(code >> 56, i64::from(action_types::SELECT_CARDS));
        assert_eq!(code & 0xFF_FFFF, (4 << 16) | (6 << 8) | 255);
    }

    #[test]
    fn test_swipe_keeps_its_end_and_duration() {
        let code = encode_action(&ShebaAction::Swipe {
            start_x: 3199,
            start_y: 800,
            end_x: 960,
            end_y: 400,
            duration_ms: 500,
        });
        assert_eq!(code >> 56, i64::from(action_types::SWIPE));
        let field = |shift: u32| (code >> shift) & 0xFFF;
        assert_eq!(
            [field(44), field(32), field(20), field(8)],
            [3199, 800, 960, 400]
        );
        assert_eq!((code & 0xFF) * 10, 500);
    }
}
