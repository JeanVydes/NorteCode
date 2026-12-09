//! Index the session forest once per projection, including folded and cyclic branches.
use super::{HashSet, SessionOrder, SessionRow, SessionsPage};
impl SessionsPage {
    pub(super) fn turn_count(&self, index: usize) -> u64 {
        let Some(session) = self.sessions.get(index) else {
            return 0;
        };
        session.turn_count.unwrap_or_else(|| {
            self.usage
                .get(&session.session_id)
                .map_or(0, |usage| usage.turns.len() as u64)
        })
    }

    fn order_value(&self, index: usize) -> i64 {
        let Some(session) = self.sessions.get(index) else {
            return i64::MIN;
        };
        match self.order {
            SessionOrder::Updated => session
                .last_activity_at
                .or(session.updated_at)
                .or(session.created_at)
                .unwrap_or(i64::MIN),
            SessionOrder::Created => session.created_at.unwrap_or(i64::MIN),
            SessionOrder::Turns => i64::try_from(self.turn_count(index)).unwrap_or(i64::MAX),
        }
    }

    fn sorted_indices(&self, mut indices: Vec<usize>) -> Vec<usize> {
        indices.sort_by(|left, right| {
            self.order_value(*right)
                .cmp(&self.order_value(*left))
                .then_with(|| {
                    self.sessions
                        .get(*left)
                        .map(|s| &s.session_id)
                        .cmp(&self.sessions.get(*right).map(|s| &s.session_id))
                })
        });
        indices
    }

    pub(super) fn visible_rows(&self) -> Vec<SessionRow> {
        use std::collections::HashMap;
        let ordered = self.sorted_indices((0..self.sessions.len()).collect());
        let by_id: HashMap<_, _> = self
            .sessions
            .iter()
            .enumerate()
            .map(|(i, s)| (s.session_id.as_str(), i))
            .collect();
        let parents: Vec<_> = self
            .sessions
            .iter()
            .map(|s| {
                s.parent_session_id
                    .as_deref()
                    .and_then(|id| by_id.get(id).copied())
            })
            .collect();
        let mut children: HashMap<usize, Vec<usize>> = HashMap::new();
        let mut roots = Vec::new();
        for &i in &ordered {
            if let Some(parent) = parents.get(i).copied().flatten() {
                children.entry(parent).or_default().push(i);
            } else {
                roots.push(i);
            }
        }
        // Identify rootless components once, even when their descendants stay folded.
        let mut resolved = HashSet::new();
        for &i in &ordered {
            let mut current = Some(i);
            let mut path = HashSet::new();
            while let Some(node) = current {
                if resolved.contains(&node) {
                    break;
                }
                if !path.insert(node) {
                    roots.push(node);
                    break;
                }
                current = parents.get(node).copied().flatten();
            }
            resolved.extend(path);
        }
        let mut pending: Vec<_> = roots.into_iter().rev().map(|i| (i, 0usize)).collect();
        let mut seen = HashSet::new();
        let mut rows = Vec::new();
        while let Some((index, depth)) = pending.pop() {
            if !seen.insert(index) {
                continue;
            }
            let Some(session) = self.sessions.get(index) else {
                continue;
            };
            let expanded = self.expanded.contains(&session.session_id);
            let descendants = children.get(&index);
            rows.push(SessionRow {
                index,
                depth,
                expanded,
                has_children: descendants.is_some(),
            });
            if expanded && let Some(kids) = descendants {
                pending.extend(kids.iter().rev().map(|i| (*i, depth.saturating_add(1))));
            }
        }
        rows
    }
}
