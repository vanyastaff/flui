//! Linear-time sibling conflict summary for pending semantics fragments.
//!
//! During semantics tree assembly, a parent that can absorb pending children
//! must displace any absorbed child that conflicts with another absorbed
//! sibling ([`SemanticsConfiguration::can_join`]) or cannot stay beside a
//! sibling the parent already refused ([`SemanticsConfiguration::can_stay_beside`]).
//! Folding every pending sibling into one stack-allocated
//! [`SiblingConflictSummary`] answers that question in `O(K)` time with zero
//! heap allocations instead of `K(K - 1) / 2` pairwise comparisons.

use crate::SemanticsConfiguration;

#[derive(Debug, Clone, Copy, Default)]
enum DistinctIds<'a> {
    #[default]
    None,
    One(&'a str),
    Many,
}

impl<'a> DistinctIds<'a> {
    #[inline]
    fn observe(&mut self, id: Option<&'a str>) {
        let Some(id) = id else {
            return;
        };
        *self = match *self {
            Self::None => Self::One(id),
            Self::One(existing) if existing == id => Self::One(existing),
            Self::One(_) | Self::Many => Self::Many,
        };
    }

    #[inline]
    fn has_other_than(self, mine: &str) -> bool {
        match self {
            Self::None => false,
            Self::One(existing) => existing != mine,
            Self::Many => true,
        }
    }
}

/// Summary of pending sibling [`SemanticsConfiguration`]s under one parent,
/// supporting `O(K)` conflict detection with zero heap allocations.
#[derive(Debug, Clone, Copy)]
pub struct SiblingConflictSummary<'a> {
    names_a_control: bool,
    absorbed_count: usize,
    all_absorbed_ids: DistinctIds<'a>,
    annotated_absorbed_ids: DistinctIds<'a>,
    annotated_native_views: usize,
    annotated_disabled: usize,
    disabling_action_holders: usize,
    absorbed_bits_once: u128,
    absorbed_bits_twice: u128,
    absorbed_explicit_foldable: usize,
    absorbed_explicit_rigid: usize,
    refused_bits: u128,
    refused_has_explicit_role: bool,
}

impl<'a> SiblingConflictSummary<'a> {
    /// An empty summary for siblings beneath a parent with `names_a_control`.
    #[inline]
    #[must_use]
    pub const fn new(names_a_control: bool) -> Self {
        Self {
            names_a_control,
            absorbed_count: 0,
            all_absorbed_ids: DistinctIds::None,
            annotated_absorbed_ids: DistinctIds::None,
            annotated_native_views: 0,
            annotated_disabled: 0,
            disabling_action_holders: 0,
            absorbed_bits_once: 0,
            absorbed_bits_twice: 0,
            absorbed_explicit_foldable: 0,
            absorbed_explicit_rigid: 0,
            refused_bits: 0,
            refused_has_explicit_role: false,
        }
    }

    /// Fold one pending sibling into the summary; `refused_by_parent` is true
    /// when the parent already refused to absorb `config`.
    #[inline]
    pub fn observe(&mut self, config: &'a SemanticsConfiguration, refused_by_parent: bool) {
        if refused_by_parent {
            if config.is_annotated() {
                self.refused_bits |= config.share_conflict_bits();
                self.refused_has_explicit_role |= config.has_explicit_role();
            }
            return;
        }

        self.absorbed_count += 1;
        let id = config.identifier();
        self.all_absorbed_ids.observe(id);
        if config.has_disabling_user_actions() {
            self.disabling_action_holders += 1;
        }

        if !config.is_annotated() {
            return;
        }

        self.annotated_absorbed_ids.observe(id);
        if config.native_view().is_some() {
            self.annotated_native_views += 1;
        }
        if config.is_enabled() == Some(false) {
            self.annotated_disabled += 1;
        }
        let bits = config.share_conflict_bits();
        self.absorbed_bits_twice |= self.absorbed_bits_once & bits;
        self.absorbed_bits_once |= bits;
        if config.has_explicit_role() {
            if self.names_a_control && config.has_naming_role() {
                self.absorbed_explicit_foldable += 1;
            } else {
                self.absorbed_explicit_rigid += 1;
            }
        }
    }

    /// Whether an absorbed sibling `config` must be displaced into a node of
    /// its own because `!config.can_join(other_absorbed, names_a_control)` for
    /// some other absorbed sibling or
    /// `!config.can_stay_beside(refused, names_a_control)` for some refused
    /// sibling.
    #[inline]
    #[must_use]
    pub fn displaces(&self, config: &SemanticsConfiguration) -> bool {
        let annotated = config.is_annotated();
        let has_native_view = annotated && config.native_view().is_some();
        let is_disabled = annotated && config.is_enabled() == Some(false);
        let has_disabling_actions = config.has_disabling_user_actions();

        // `config.keeps_apart(other)` for some other absorbed sibling `other`:
        let keeps_other_apart = config
            .identifier()
            .is_some_and(|mine| self.annotated_absorbed_ids.has_other_than(mine))
            || (self.annotated_native_views - usize::from(has_native_view)) > 0
            || (has_disabling_actions && (self.annotated_disabled - usize::from(is_disabled)) > 0);
        if keeps_other_apart {
            return true;
        }

        if !annotated {
            return false;
        }

        // `other.keeps_apart(config)` for some other absorbed sibling `other`:
        let other_keeps_apart = config
            .identifier()
            .is_some_and(|mine| self.all_absorbed_ids.has_other_than(mine))
            || (has_native_view && self.absorbed_count >= 2)
            || (is_disabled
                && (self.disabling_action_holders - usize::from(has_disabling_actions)) > 0);
        if other_keeps_apart {
            return true;
        }

        let bits = config.share_conflict_bits();
        if (bits & (self.absorbed_bits_twice | self.refused_bits)) != 0 {
            return true;
        }

        if config.has_explicit_role() {
            let foldable = self.names_a_control && config.has_naming_role();
            if foldable {
                if self.absorbed_explicit_rigid > 0 {
                    return true;
                }
            } else {
                let other_absorbed_explicit =
                    self.absorbed_explicit_foldable + self.absorbed_explicit_rigid - 1;
                if other_absorbed_explicit > 0 || self.refused_has_explicit_role {
                    return true;
                }
            }
        }

        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        LiveSetting, NumericRange, SemanticsAction, SemanticsActionHandler, SemanticsRole, Toggled,
    };

    fn quadratic_oracle(
        configs: &[SemanticsConfiguration],
        refused: &[bool],
        names_a_control: bool,
    ) -> Vec<bool> {
        let mut displaced = vec![false; configs.len()];
        for index in 0..configs.len() {
            for sibling_index in 0..index {
                let compatible = match (refused[index], refused[sibling_index]) {
                    (true, true) => continue,
                    (true, false) => {
                        configs[sibling_index].can_stay_beside(&configs[index], names_a_control)
                    }
                    (false, true) => {
                        configs[index].can_stay_beside(&configs[sibling_index], names_a_control)
                    }
                    (false, false) => {
                        configs[index].can_join(&configs[sibling_index], names_a_control)
                    }
                };
                if !compatible {
                    if !refused[index] {
                        displaced[index] = true;
                    }
                    if !refused[sibling_index] {
                        displaced[sibling_index] = true;
                    }
                }
            }
        }
        displaced
    }

    fn linear_summary(
        configs: &[SemanticsConfiguration],
        refused: &[bool],
        names_a_control: bool,
    ) -> Vec<bool> {
        let mut summary = SiblingConflictSummary::new(names_a_control);
        for (config, &is_refused) in configs.iter().zip(refused) {
            summary.observe(config, is_refused);
        }
        configs
            .iter()
            .zip(refused)
            .map(|(config, &is_refused)| !is_refused && summary.displaces(config))
            .collect()
    }

    fn sample_config(mut rng: u64) -> SemanticsConfiguration {
        let mut next = || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        let mut c = SemanticsConfiguration::new();
        match next() % 5 {
            1 => c.set_identifier("alpha"),
            2 => c.set_identifier("beta"),
            _ => {}
        }
        // Leave ~20% unannotated (identifier-only or completely blank) to test keeps_apart asymmetry.
        if next() % 5 == 0 {
            return c;
        }
        match next() % 7 {
            0 => c.set_label("label"),
            1 => c.set_role(SemanticsRole::Button),
            2 => c.set_role(SemanticsRole::Image),
            3 => c.set_role(SemanticsRole::Heading),
            4 => c.set_scopes_route(true),
            _ => {}
        }
        match next() % 6 {
            0 => c.set_enabled(Some(false)),
            1 => c.set_enabled(Some(true)),
            2 => c.set_toggled(Some(Toggled::On)),
            3 => c.set_selected(true),
            4 => c.set_focused(true),
            _ => {}
        }
        match next() % 7 {
            0 => c.add_action(SemanticsAction::Click, SemanticsActionHandler::new(|_| {})),
            1 => c.add_action(SemanticsAction::Focus, SemanticsActionHandler::new(|_| {})),
            2 => {
                let _ = c.add_custom_action("act", SemanticsActionHandler::new(|_| {}));
            }
            3 => c.set_value("non-empty"),
            4 => c.set_live_region(LiveSetting::Polite),
            5 => c.set_position_in_set(0),
            _ => {}
        }
        if next() % 11 == 0 {
            c.set_numeric_range(NumericRange::try_new(1.0, 0.0, 10.0, 1.0).unwrap());
        }
        c
    }

    #[test]
    fn sibling_conflict_summary_matches_quadratic_oracle() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        for round in 0..1_500_u64 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let len = (round % 14) as usize;
            let names_a_control = (round & 1) != 0;
            let mut configs = Vec::with_capacity(len);
            let mut refused = Vec::with_capacity(len);
            for i in 0..len {
                seed ^= (i as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
                configs.push(sample_config(seed));
                refused.push((seed >> 5).trailing_zeros() >= 2);
            }
            let expected = quadratic_oracle(&configs, &refused, names_a_control);
            let actual = linear_summary(&configs, &refused, names_a_control);
            assert_eq!(
                actual, expected,
                "round {round} (names_a_control={names_a_control}, refused={refused:?})"
            );
        }
    }

    #[test]
    fn sibling_conflict_summary_handles_thousands_of_siblings_linearly() {
        let mut configs = Vec::with_capacity(2_048);
        for i in 0..2_048 {
            let mut c = SemanticsConfiguration::new();
            c.set_label(format!("item {i}"));
            configs.push(c);
        }
        let refused = vec![false; configs.len()];
        let displaced = linear_summary(&configs, &refused, false);
        assert!(displaced.iter().all(|&d| !d));

        // Introducing two click handlers among 2,048 siblings displaces only those two.
        configs[17].add_action(SemanticsAction::Click, SemanticsActionHandler::new(|_| {}));
        configs[1_900].add_action(SemanticsAction::Click, SemanticsActionHandler::new(|_| {}));
        let displaced = linear_summary(&configs, &refused, false);
        for (i, &d) in displaced.iter().enumerate() {
            assert_eq!(d, i == 17 || i == 1_900, "unexpected displacement at {i}");
        }
    }
}
