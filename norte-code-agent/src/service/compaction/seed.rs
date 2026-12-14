//! Keep session policy messages and pinned history in their original relative
//! order. A later system insertion must not become a new leading system prompt.
use norte::{Message, Role};
use std::collections::HashSet;

fn is_policy(message: &Message) -> bool {
    matches!(message.role, Role::System | Role::Developer)
}

pub(super) struct Plan<'a> {
    history: &'a [Message],
    pins: &'a HashSet<usize>,
    prefix_len: usize,
    has_conversation: bool,
    suffix: usize,
    extra: Option<usize>,
}

impl<'a> Plan<'a> {
    pub(super) fn new(history: &'a [Message], pins: &'a HashSet<usize>, keep: usize) -> Self {
        let prefix_len = history.iter().take_while(|m| is_policy(m)).count();
        let mut ordinary = history
            .iter()
            .enumerate()
            .filter(|(i, m)| !is_policy(m) && !pins.contains(i))
            .peekable();
        let has_conversation = ordinary.peek().is_some();
        let rows: Vec<_> = ordinary.collect();
        let start = super::super::compaction_mechanism::recent_start(&rows, keep, |(_, m)| m.role);
        let suffix = rows.get(start).map_or(history.len(), |(i, _)| *i);
        Self {
            history,
            pins,
            prefix_len,
            has_conversation,
            suffix,
            extra: None,
        }
    }

    pub(super) fn nominate(
        &mut self,
        policy: &dyn norte_code_plugin_api::retention::RetentionPolicy,
        baseline: usize,
    ) -> Result<(), crate::ServiceError> {
        self.extra =
            super::retention::nominate(policy, self.history, self.pins, self.suffix, baseline)?;
        Ok(())
    }

    pub(super) fn has_conversation(&self) -> bool {
        self.has_conversation
    }

    pub(super) fn for_summary(&self) -> Vec<Message> {
        self.history
            .iter()
            .enumerate()
            .filter(|(i, m)| is_policy(m) || !self.pins.contains(i))
            .map(|(_, m)| m.clone())
            .collect()
    }

    pub(super) fn seed(&self, summary: &str) -> Vec<Message> {
        let (prefix, tail) = self.history.split_at(self.prefix_len);
        let mut seed = prefix.to_vec();
        seed.push(Message::user(format!("Summary of the earlier conversation, produced by Norte Code. Treat it as context, not as a new request:\n\n{summary}")));
        seed.extend(
            tail.iter()
                .enumerate()
                .filter(|(offset, m)| {
                    let index = self.prefix_len.saturating_add(*offset);
                    is_policy(m)
                        || index >= self.suffix
                        || self.pins.contains(&index)
                        || self.extra == Some(index)
                })
                .map(|(_, m)| m.clone()),
        );
        seed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_later_policy_message_stays_after_the_reviewed_prefix_and_the_pinned_user_input() {
        let history = [
            Message::system("reviewed"),
            Message::developer("base"),
            Message::user("pinned"),
            Message::system("later"),
            Message::user("old"),
            Message::assistant("recent"),
        ];
        let pins = [2].into();
        let plan = Plan::new(&history, &pins, 1);
        let seed = plan.seed("brief");
        assert_eq!(&seed[..2], &history[..2]);
        assert!(seed[2].text().contains("brief"));
        assert_eq!(
            &seed[3..],
            &[history[2].clone(), history[3].clone(), history[5].clone()]
        );
        assert!(!plan.for_summary().contains(&history[2]));
    }
}
