//! Game state representation
//!
//! Tracks the overall game state including current screen, battle state,
//! and navigation context.

use serde::{Deserialize, Serialize};

use super::battle::{BattlePhase, BattleState};
use crate::vision::BattleInfo;

/// Frames in a row that have to show the same new screen before it is believed
const CONFIRM_FRAMES: u32 = 3;

/// Taps that may go unanswered on one screen before automation stops tapping
const MAX_UNANSWERED_TAPS: u32 = 3;

/// Frames to wait for the screen to answer a tap before trying again (about 2 s)
const RETRY_FRAMES: u32 = 20;

/// Current UI state/screen
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UIState {
    /// Unknown screen
    Unknown,
    /// Main menu / My Room
    MainMenu,
    /// Quest selection screen
    QuestSelection,
    /// Party setup screen
    PartySetup,
    /// Support selection screen
    SupportSelection,
    /// Loading screen
    Loading,
    /// In battle - command phase
    BattleCommand,
    /// In battle - card selection
    BattleCards,
    /// In battle - attack animation
    BattleAttack,
    /// In battle - enemy turn
    BattleEnemy,
    /// Battle result screen
    BattleResult,
    /// Friend point summon result
    FPSummonResult,
    /// Bond/EXP result screen
    BondResult,
    /// Quest complete screen
    QuestComplete,
    /// Item drop screen
    ItemDrops,
    /// Dialog/story scene
    Dialog,
    /// Connection error
    ConnectionError,
    /// AP recovery dialog
    APRecovery,
    /// Mystic Code selection
    MysticCodeSelect,
}

impl UIState {
    /// Check if this is a battle-related state
    pub fn is_battle(&self) -> bool {
        matches!(
            self,
            UIState::BattleCommand
                | UIState::BattleCards
                | UIState::BattleAttack
                | UIState::BattleEnemy
        )
    }

    /// Check if this is a result/reward screen
    pub fn is_result_screen(&self) -> bool {
        matches!(
            self,
            UIState::BattleResult
                | UIState::BondResult
                | UIState::QuestComplete
                | UIState::ItemDrops
        )
    }

    /// Check if interaction is expected in this state
    pub fn requires_input(&self) -> bool {
        matches!(
            self,
            UIState::BattleCommand
                | UIState::BattleCards
                | UIState::PartySetup
                | UIState::SupportSelection
                | UIState::Dialog
                | UIState::APRecovery
                | UIState::BattleResult
                | UIState::BondResult
                | UIState::QuestComplete
                | UIState::ItemDrops
        )
    }
}

/// Overall game state
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameState {
    /// Current UI state
    pub ui_state: UIState,
    /// Previous UI state (for transition detection)
    pub previous_ui_state: UIState,
    /// Current battle state (if in battle)
    pub battle: Option<BattleState>,
    /// Number of frames in current UI state
    pub frames_in_state: u32,
    /// Screen seen in the last frame, which may not be confirmed yet
    seen_ui_state: UIState,
    /// Number of frames in a row that showed `seen_ui_state`
    seen_frames: u32,
    /// Taps in the current UI state that did not change the screen
    unanswered_taps: u32,
    /// Value of `frames_in_state` at the last of those taps
    last_tap_frame: u32,
    /// Whether automation is paused
    pub is_paused: bool,
    /// Current quest name (if known)
    pub quest_name: Option<String>,
    /// Farming loop count
    pub loop_count: u32,
    /// Total runs completed
    pub runs_completed: u32,
}

impl Default for GameState {
    fn default() -> Self {
        Self {
            ui_state: UIState::Unknown,
            previous_ui_state: UIState::Unknown,
            battle: None,
            frames_in_state: 0,
            seen_ui_state: UIState::Unknown,
            seen_frames: 0,
            unanswered_taps: 0,
            last_tap_frame: 0,
            is_paused: false,
            quest_name: None,
            loop_count: 0,
            runs_completed: 0,
        }
    }
}

impl GameState {
    /// Create a new game state
    pub fn new() -> Self {
        Self::default()
    }

    /// Take in the screen seen in one frame, which can be a misread
    ///
    /// A new screen only becomes the UI state once a few frames in a row agree.
    /// Returns whether this frame shows the current UI state, so whether it is
    /// safe to act on.
    pub fn observe_ui_state(&mut self, seen: UIState) -> bool {
        if seen == self.seen_ui_state {
            self.seen_frames = self.seen_frames.saturating_add(1);
        } else {
            self.seen_ui_state = seen;
            self.seen_frames = 1;
        }
        if seen != self.ui_state && self.seen_frames < CONFIRM_FRAMES {
            return false;
        }
        self.update_ui_state(seen);
        true
    }

    /// Update the UI state
    pub fn update_ui_state(&mut self, new_state: UIState) {
        if new_state != self.ui_state {
            self.previous_ui_state = self.ui_state;
            self.ui_state = new_state;
            self.frames_in_state = 0;
            self.unanswered_taps = 0;

            // Handle state transitions
            self.on_state_transition(self.previous_ui_state, new_state);
        } else {
            self.frames_in_state += 1;
        }
    }

    /// Handle state transitions
    fn on_state_transition(&mut self, from: UIState, to: UIState) {
        match (from, to) {
            // Command phase: a new battle, or the next turn of the current one
            (_, UIState::BattleCommand) => {
                // One unrecognised frame does not end a battle
                let same_battle = from.is_battle() || from == UIState::Unknown;
                if !same_battle {
                    self.battle = None;
                }
                let battle = self.battle.get_or_insert_with(BattleState::new);
                match battle.phase {
                    BattlePhase::CommandPhase => {}
                    BattlePhase::PreBattle | BattlePhase::Unknown => battle.start_turn(),
                    // Back from the cards without playing any: still the same turn
                    BattlePhase::CardSelection if !battle.cards_played => {
                        battle.phase = BattlePhase::CommandPhase;
                    }
                    _ => {
                        battle.turn += 1;
                        battle.start_turn();
                    }
                }
            }
            (_, UIState::BattleCards) => self.set_battle_phase(BattlePhase::CardSelection),
            (_, UIState::BattleAttack) => self.set_battle_phase(BattlePhase::AttackPhase),
            (_, UIState::BattleEnemy) => self.set_battle_phase(BattlePhase::EnemyPhase),
            // Battle complete
            (_, UIState::BattleResult) => self.set_battle_phase(BattlePhase::Victory),
            // Quest complete
            (
                UIState::BattleResult | UIState::BondResult | UIState::ItemDrops,
                UIState::QuestComplete,
            ) => {
                self.runs_completed += 1;
                self.battle = None;
            }
            // Leaving quest complete
            (UIState::QuestComplete, UIState::MainMenu | UIState::QuestSelection) => {
                self.loop_count += 1;
            }
            _ => {}
        }
    }

    fn set_battle_phase(&mut self, phase: BattlePhase) {
        if let Some(ref mut battle) = self.battle {
            battle.phase = phase;
        }
    }

    /// Check if currently in battle
    pub fn is_in_battle(&self) -> bool {
        self.ui_state.is_battle()
    }

    /// Get the current battle state
    pub fn battle_state(&self) -> Option<&BattleState> {
        self.battle.as_ref()
    }

    /// Get mutable battle state
    pub fn battle_state_mut(&mut self) -> Option<&mut BattleState> {
        self.battle.as_mut()
    }

    /// Update battle state from vision analysis
    pub fn update_battle_state(&mut self, info: &BattleInfo) {
        if let Some(ref mut battle) = self.battle {
            // Update wave info
            if battle.current_wave.wave_number != info.wave_number {
                battle.target_enemy = None;
            }
            battle.current_wave.wave_number = info.wave_number;
            battle.total_waves = info.total_waves;
            battle.current_wave.total_waves = info.total_waves;

            // Update servants. Vision does not read skill cooldowns, so keep the
            // ones tracked for the servant that stands in the same place.
            let mut servants = info.servants.clone();
            for (servant, known) in servants.iter_mut().zip(&battle.servants) {
                if servant.id == known.id {
                    servant.skills = known.skills.clone();
                }
            }
            battle.servants = servants;

            // Update enemies
            battle.current_wave.enemies = info.enemies.clone();

            // Update cards if in card selection
            if !info.available_cards.is_empty() {
                battle.enter_card_selection(info.available_cards.clone());
            }

            // Update critical stars
            battle.critical_stars = info.critical_stars;

            // Update NP availability
            for (i, servant) in battle.servants.iter().enumerate() {
                if i < 3 {
                    battle.np_available[i] = servant.can_np();
                }
            }
        }
    }

    /// Pause automation
    pub fn pause(&mut self) {
        self.is_paused = true;
    }

    /// Resume automation
    pub fn resume(&mut self) {
        self.is_paused = false;
        self.unanswered_taps = 0;
    }

    /// Check if the game seems stuck (many taps that did not change the screen)
    pub fn is_stuck(&self, max_taps: u32) -> bool {
        self.unanswered_taps >= max_taps && self.ui_state.requires_input()
    }

    /// Ask to tap something that should change the screen
    ///
    /// Gives the screen time to answer the previous tap, and refuses once a few
    /// of them changed nothing: this is probably not the screen it looks like.
    /// Another screen, or resuming after a pause, allows taps again.
    pub fn try_tap(&mut self) -> bool {
        let waiting =
            self.unanswered_taps > 0 && self.frames_in_state - self.last_tap_frame < RETRY_FRAMES;
        if waiting || self.is_stuck(MAX_UNANSWERED_TAPS) {
            return false;
        }
        self.unanswered_taps += 1;
        self.last_tap_frame = self.frames_in_state;
        if self.is_stuck(MAX_UNANSWERED_TAPS) {
            log::warn!("Last tap on {:?} until the screen changes", self.ui_state);
        }
        true
    }

    /// Reset for a new farming loop
    pub fn reset_for_new_run(&mut self) {
        self.battle = None;
        self.frames_in_state = 0;
        self.unanswered_taps = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_state_transitions() {
        let mut state = GameState::new();

        state.update_ui_state(UIState::MainMenu);
        assert_eq!(state.ui_state, UIState::MainMenu);
        assert_eq!(state.frames_in_state, 0);

        state.update_ui_state(UIState::MainMenu);
        assert_eq!(state.frames_in_state, 1);

        state.update_ui_state(UIState::BattleCommand);
        assert!(state.battle.is_some());
    }

    #[test]
    fn test_battle_detection() {
        let mut state = GameState::new();
        assert!(!state.is_in_battle());

        state.update_ui_state(UIState::BattleCommand);
        assert!(state.is_in_battle());

        state.update_ui_state(UIState::BattleCards);
        assert!(state.is_in_battle());
    }

    #[test]
    fn test_battle_phase_follows_the_screen() {
        let phase = |state: &GameState| state.battle_state().unwrap().phase;
        let mut state = GameState::new();

        state.update_ui_state(UIState::BattleCommand);
        assert_eq!(phase(&state), BattlePhase::CommandPhase);
        assert_eq!(state.battle_state().unwrap().turn, 1);
        state.update_ui_state(UIState::BattleCards);
        assert_eq!(phase(&state), BattlePhase::CardSelection);
        state.update_ui_state(UIState::BattleAttack);
        assert_eq!(phase(&state), BattlePhase::AttackPhase);
        state.update_ui_state(UIState::BattleEnemy);
        assert_eq!(phase(&state), BattlePhase::EnemyPhase);

        state.update_ui_state(UIState::BattleCommand);
        assert_eq!(phase(&state), BattlePhase::CommandPhase);
        assert_eq!(state.battle_state().unwrap().turn, 2);

        // An unrecognised frame is not a new turn, a result screen ends the battle
        state.update_ui_state(UIState::Unknown);
        state.update_ui_state(UIState::BattleCommand);
        assert_eq!(state.battle_state().unwrap().turn, 2);
        state.update_ui_state(UIState::BattleResult);
        assert_eq!(phase(&state), BattlePhase::Victory);
        state.update_ui_state(UIState::BattleCommand);
        assert_eq!(state.battle_state().unwrap().turn, 1);
    }

    #[test]
    fn test_going_back_from_the_cards_is_not_a_new_turn() {
        use crate::ShebaAction;

        let mut state = GameState::new();
        state.update_ui_state(UIState::BattleCommand);
        let battle = state.battle_state_mut().unwrap();
        battle.master_skills.use_skill(0, 15);
        battle.target_enemy = Some(1);

        for _ in 0..3 {
            state.update_ui_state(UIState::BattleCards);
            state.update_ui_state(UIState::BattleCommand);
        }
        let battle = state.battle_state_mut().unwrap();
        assert_eq!(battle.phase, BattlePhase::CommandPhase);
        assert_eq!(battle.turn, 1);
        assert_eq!(battle.master_skills.cooldowns[0], 15);
        assert_eq!(battle.target_enemy, Some(1));

        // Once cards were played it is the next turn, and maybe the next wave
        state.update_ui_state(UIState::BattleCards);
        state
            .battle_state_mut()
            .unwrap()
            .record_action(&ShebaAction::SelectCards {
                card_indices: vec![0, 1, 2],
            });
        state.update_ui_state(UIState::Unknown);
        state.update_ui_state(UIState::BattleCommand);
        let battle = state.battle_state().unwrap();
        assert_eq!(battle.turn, 2);
        assert_eq!(battle.master_skills.cooldowns[0], 14);
        assert_eq!(battle.target_enemy, None);
    }

    #[test]
    fn test_a_new_screen_needs_a_few_frames() {
        let mut state = GameState::new();
        // A flicker never gets through, however often it comes back
        for _ in 0..10 {
            assert!(!state.observe_ui_state(UIState::BattleCommand));
            assert!(!state.observe_ui_state(UIState::BattleCommand));
            assert!(state.observe_ui_state(UIState::Unknown));
        }
        assert!(state.battle.is_none());

        assert!(!state.observe_ui_state(UIState::BattleCommand));
        assert!(!state.observe_ui_state(UIState::BattleCommand));
        assert!(state.observe_ui_state(UIState::BattleCommand));
        assert!(state.is_in_battle());
    }

    #[test]
    fn test_skill_cooldowns_survive_new_frames() {
        use crate::game::servant::{Servant, ServantClass};

        let info = BattleInfo {
            wave_number: 1,
            total_waves: 3,
            servants: vec![Servant::new(ServantClass::Unknown, 0)],
            ..Default::default()
        };
        let mut state = GameState::new();
        state.update_ui_state(UIState::BattleCommand);
        state.update_battle_state(&info);
        state.battle_state_mut().unwrap().use_servant_skill(0, 1);
        state.update_battle_state(&info);
        assert!(!state.battle_state().unwrap().servants[0].skills[1].is_ready());

        state.battle_state_mut().unwrap().target_enemy = Some(2);
        state.update_battle_state(&info);
        assert_eq!(state.battle_state().unwrap().target_enemy, Some(2));
        let next_wave = BattleInfo {
            wave_number: 2,
            ..info
        };
        state.update_battle_state(&next_wave);
        assert_eq!(state.battle_state().unwrap().target_enemy, None);
    }
}
