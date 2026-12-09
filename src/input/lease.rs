use std::collections::HashMap;

use super::TerminalKey;
use crossterm::event::KeyCode;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ForwardedInputLease<Target> {
    pub(crate) target: Target,
    pub(crate) key: TerminalKey,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum InputLease<Context, Target> {
    Forwarded(ForwardedInputLease<Target>),
    // Reprocess repeats only while the press's original context is still active.
    Consumed(Option<Context>),
}

pub(crate) enum RepeatPlan<Target> {
    Forwarded(Target),
    Reprocess,
    Ignore,
}

/// One table per client, keyed by layout-aware key identity (not modifiers).
pub(crate) struct InputLeaseTable<Context, Target> {
    leases: HashMap<KeyCode, InputLease<Context, Target>>,
}

impl<Context, Target> Default for InputLeaseTable<Context, Target> {
    fn default() -> Self {
        Self {
            leases: HashMap::new(),
        }
    }
}

impl<Context: Eq, Target: Clone> InputLeaseTable<Context, Target> {
    pub(crate) fn begin_press(&mut self, key: &TerminalKey) {
        // Kitty reports repeats explicitly. A new non-text press supersedes a stale lease.
        if key.generated_text.is_none() {
            self.leases.remove(&key.identity());
        }
    }

    pub(crate) fn complete_press(
        &mut self,
        key: TerminalKey,
        host_reports_key_releases: bool,
        initial_context: Context,
        resulting_context: Context,
        target: Option<Target>,
    ) {
        if key.generated_text.is_some() && !host_reports_key_releases {
            return;
        }
        let identity = key.identity();
        if let Some(target) = target {
            self.leases.insert(
                identity,
                InputLease::Forwarded(ForwardedInputLease { target, key }),
            );
        } else {
            self.leases.entry(identity).or_insert_with(|| {
                InputLease::Consumed(
                    (initial_context == resulting_context).then_some(initial_context),
                )
            });
        }
    }

    pub(crate) fn plan_repeat(
        &mut self,
        identity: KeyCode,
        current_context: &Context,
    ) -> RepeatPlan<Target> {
        match self.leases.get_mut(&identity) {
            Some(InputLease::Forwarded(lease)) => RepeatPlan::Forwarded(lease.target.clone()),
            Some(InputLease::Consumed(context)) => {
                if context.as_ref() == Some(current_context) {
                    RepeatPlan::Reprocess
                } else {
                    *context = None;
                    RepeatPlan::Ignore
                }
            }
            None => RepeatPlan::Reprocess,
        }
    }

    pub(crate) fn remove(&mut self, identity: KeyCode) -> Option<InputLease<Context, Target>> {
        self.leases.remove(&identity)
    }

    /// A shifted text press ("?") may be released as the unshifted key ("/").
    /// Infer that match only if no other forwarded or consumed key is held.
    pub(crate) fn remove_sole_text_press(&mut self) -> Option<InputLease<Context, Target>> {
        if self.leases.len() != 1 {
            return None;
        }
        let (&identity, lease) = self.leases.iter().next()?;
        if matches!(lease, InputLease::Forwarded(lease) if lease.key.generated_text.is_some()) {
            self.remove(identity)
        } else {
            None
        }
    }

    pub(crate) fn drain_forwarded(
        &mut self,
    ) -> impl Iterator<Item = ForwardedInputLease<Target>> + '_ {
        self.leases.drain().filter_map(|(_, lease)| match lease {
            InputLease::Forwarded(lease) => Some(lease),
            InputLease::Consumed(_) => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    type Leases = InputLeaseTable<u8, u64>;

    #[test]
    fn drain_returns_forwarded_and_discards_consumed_leases() {
        let key = TerminalKey::new(KeyCode::Esc, KeyModifiers::empty());
        let consumed = TerminalKey::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        let mut leases = Leases::default();
        leases.complete_press(key.clone(), true, 0, 0, Some(10));
        leases.complete_press(consumed, true, 0, 0, None);
        assert_eq!(
            leases.drain_forwarded().collect::<Vec<_>>(),
            vec![ForwardedInputLease { target: 10, key }]
        );
        assert!(leases.leases.is_empty());
    }

    #[test]
    fn reported_text_repeats_and_release_keep_press_target() {
        let key = TerminalKey::new(KeyCode::Char('/'), KeyModifiers::SHIFT)
            .with_generated_text(Some("/".into()));
        let id = key.identity();
        let mut leases = Leases::default();
        leases.complete_press(key.clone(), true, 0, 0, Some(10));
        assert!(matches!(
            leases.plan_repeat(id, &1),
            RepeatPlan::Forwarded(10)
        ));
        assert_eq!(
            leases.remove(id),
            Some(InputLease::Forwarded(ForwardedInputLease {
                target: 10,
                key
            }))
        );
    }

    #[test]
    fn unreported_text_does_not_create_a_release_lease() {
        let key = TerminalKey::new(KeyCode::Char('/'), KeyModifiers::SHIFT)
            .with_generated_text(Some("/".into()));
        let mut leases = Leases::default();
        leases.complete_press(key, false, 0, 0, Some(10));
        assert!(leases.leases.is_empty());
    }

    #[test]
    fn consumed_repeats_stop_after_context_change_until_a_new_press() {
        let key = TerminalKey::new(KeyCode::Esc, KeyModifiers::empty());
        let id = key.identity();
        let mut leases = Leases::default();
        leases.complete_press(key.clone(), true, 0, 0, None);
        assert!(matches!(leases.plan_repeat(id, &0), RepeatPlan::Reprocess));
        assert!(matches!(leases.plan_repeat(id, &1), RepeatPlan::Ignore));
        assert!(matches!(leases.plan_repeat(id, &0), RepeatPlan::Ignore));
        leases.begin_press(&key);
        leases.complete_press(key, true, 0, 0, None);
        assert!(matches!(leases.plan_repeat(id, &0), RepeatPlan::Reprocess));
    }
}
