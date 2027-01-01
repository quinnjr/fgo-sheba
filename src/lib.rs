//! FGO Sheba - AI-powered Fate/Grand Order automation for Android
//!
//! This library provides the core functionality for automating FGO gameplay,
//! including screen capture processing, card recognition, battle AI, and
//! touch input generation.
//!
//! ## Anti-Detection
//!
//! The `stealth` module provides humanization features to make automation
//! less detectable by adding realistic variance to timing and positions.

pub mod ai;
pub mod android;
pub mod config;
pub mod game;
pub mod stealth;
pub mod vision;

use once_cell::sync::OnceCell;
use std::sync::Mutex;

use crate::ai::BattleAI;
use crate::config::Settings;
use crate::game::state::GameState;
use crate::vision::VisionSystem;

/// Global application state
pub struct Sheba {
    pub vision: VisionSystem,
    pub ai: BattleAI,
    pub game_state: GameState,
    pub settings: Settings,
}

impl Sheba {
    /// Create a new Sheba instance with the given settings
    pub fn new(settings: Settings) -> Self {
        Self {
            vision: VisionSystem::new(),
            ai: BattleAI::new(),
            game_state: GameState::new(),
            settings,
        }
    }

    /// Process a frame from the screen capture
    pub fn process_frame(&mut self, frame_data: &[u8], width: u32, height: u32) -> ShebaAction {
        // Update vision system with new frame
        if let Err(e) = self.vision.update_frame(frame_data, width, height) {
            log::error!("Failed to process frame: {}", e);
            return ShebaAction::None;
        }

        // Detect current UI state
        let ui_state = self.vision.detect_ui_state();
        let confirmed = self.game_state.observe_ui_state(ui_state);

        if self.game_state.is_paused || !confirmed {
            return ShebaAction::None;
        }

        // If in battle, process battle logic
        if self.game_state.is_in_battle() {
            self.process_battle()
        } else {
            ShebaAction::None
        }
    }

    /// Process battle logic and return the next action
    fn process_battle(&mut self) -> ShebaAction {
        // Get current battle state from vision
        let battle_info = self.vision.analyze_battle_screen();

        // Update game state with battle info
        self.game_state.update_battle_state(&battle_info);

        // Get AI decision
        if let Some(battle_state) = self.game_state.battle_state() {
            let action = self.ai.decide_action(battle_state, &self.settings);

            // These should lead to another screen, so do not repeat them blindly
            let changes_screen = matches!(
                action,
                ShebaAction::TapAttack | ShebaAction::SelectCards { .. }
            );
            if changes_screen && !self.game_state.try_tap() {
                return ShebaAction::None;
            }

            if let Some(battle_state) = self.game_state.battle_state_mut() {
                battle_state.record_action(&action);
            }
            action
        } else {
            ShebaAction::None
        }
    }
}

/// Actions that Sheba can perform
#[derive(Debug, Clone)]
pub enum ShebaAction {
    /// No action needed
    None,
    /// Tap at a specific screen coordinate
    Tap { x: i32, y: i32 },
    /// Swipe from one point to another
    Swipe {
        start_x: i32,
        start_y: i32,
        end_x: i32,
        end_y: i32,
        duration_ms: u32,
    },
    /// Wait for a specified duration
    Wait { duration_ms: u32 },
    /// Select cards in order (indices 0-4)
    SelectCards { card_indices: Vec<usize> },
    /// Use a skill (servant index 0-2, skill index 0-2, optional target 0-2)
    UseSkill {
        servant_idx: usize,
        skill_idx: usize,
        target: Option<usize>,
    },
    /// Use Noble Phantasm (servant index 0-2)
    UseNP { servant_idx: usize },
    /// Target an enemy (index 0-2)
    TargetEnemy { enemy_idx: usize },
    /// Tap the Attack button to enter card selection
    TapAttack,
    /// Confirm Master Skill usage
    UseMasterSkill {
        skill_idx: usize,
        target: Option<usize>,
    },
}

/// Global Sheba instance for JNI access
static SHEBA_INSTANCE: OnceCell<Mutex<Sheba>> = OnceCell::new();

/// Initialize the global Sheba instance
///
/// Starting again replaces the previous instance: its settings, its battle and
/// the pause that stopping the automation leaves behind.
pub fn init_sheba(settings: Settings) {
    let instance = SHEBA_INSTANCE.get_or_init(|| Mutex::new(Sheba::new(settings.clone())));
    let mut sheba = instance
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *sheba = Sheba::new(settings);
    instance.clear_poison();
}

/// Get a reference to the global Sheba instance
pub fn get_sheba() -> Option<&'static Mutex<Sheba>> {
    SHEBA_INSTANCE.get()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 1920x1080 frame that the heuristics read as the command screen
    fn command_frame() -> Vec<u8> {
        [200, 0, 0, 255].repeat(1920 * 1080)
    }

    #[test]
    fn test_pause_and_starting_again() {
        let frame = command_frame();
        // The third frame in a row is the first one that is acted on
        let next = || {
            let mut sheba = get_sheba().unwrap().lock().unwrap();
            sheba.process_frame(&frame, 1920, 1080);
            sheba.process_frame(&frame, 1920, 1080);
            sheba.process_frame(&frame, 1920, 1080)
        };

        init_sheba(Settings::default());
        assert!(matches!(next(), ShebaAction::TapAttack));
        get_sheba().unwrap().lock().unwrap().game_state.pause();
        assert!(matches!(next(), ShebaAction::None));

        let settings = Settings {
            np_threshold: 42,
            ..Default::default()
        };
        init_sheba(settings);
        assert!(matches!(next(), ShebaAction::TapAttack));
        assert_eq!(
            get_sheba().unwrap().lock().unwrap().settings.np_threshold,
            42
        );
    }

    /// A dark 640x360 frame with one coloured patch
    fn frame_with_patch(color: [u8; 4], x: usize, y: usize, w: usize, h: usize) -> Vec<u8> {
        let mut frame = [10, 10, 10, 255].repeat(640 * 360);
        for row in y..y + h {
            for px in x..x + w {
                frame[(row * 640 + px) * 4..][..4].copy_from_slice(&color);
            }
        }
        frame
    }

    fn actions(sheba: &mut Sheba, frame: &[u8], count: usize) -> Vec<ShebaAction> {
        (0..count)
            .map(|_| sheba.process_frame(frame, 640, 360))
            .filter(|action| !matches!(action, ShebaAction::None))
            .collect()
    }

    #[test]
    fn test_a_red_corner_is_not_tapped_forever() {
        let dark = frame_with_patch([10, 10, 10, 255], 0, 0, 0, 0);
        let red_corner = frame_with_patch([200, 0, 0, 255], 440, 160, 100, 100);
        let mut sheba = Sheba::new(Settings::default());

        // A short flash does nothing
        for _ in 0..50 {
            assert!(actions(&mut sheba, &red_corner, 2).is_empty());
            assert!(actions(&mut sheba, &dark, 1).is_empty());
        }

        // A lasting one gets a few taps with time to answer in between
        assert_eq!(actions(&mut sheba, &red_corner, 10).len(), 1);
        let taps = actions(&mut sheba, &red_corner, 1000);
        assert_eq!(taps.len(), 2);
        assert!(taps.iter().all(|tap| matches!(tap, ShebaAction::TapAttack)));

        // Pausing and resuming by hand, or another screen, allows taps again
        sheba.game_state.pause();
        assert!(actions(&mut sheba, &red_corner, 100).is_empty());
        sheba.game_state.resume();
        assert_eq!(actions(&mut sheba, &red_corner, 1000).len(), 3);
        actions(&mut sheba, &dark, 3);
        assert_eq!(actions(&mut sheba, &red_corner, 1000).len(), 3);
    }

    #[test]
    fn test_cards_are_not_played_forever() {
        // Red everywhere but in the corner of the attack button
        let mut cards = command_frame();
        for y in 880..980 {
            for x in 1720..1820 {
                cards[(y * 1920 + x) * 4] = 0;
            }
        }
        let mut sheba = Sheba::new(Settings::default());

        for _ in 0..3 {
            sheba.process_frame(&command_frame(), 1920, 1080);
        }
        let played = (0..100)
            .map(|_| sheba.process_frame(&cards, 1920, 1080))
            .filter(|action| matches!(action, ShebaAction::SelectCards { .. }))
            .count();
        assert_eq!(played, 3);
    }
}
