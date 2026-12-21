//! In-memory screening batch. Each session ID must be unique for the batch lifetime.
//! The caller supplies a monotonic millisecond clock and owns persistence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lease {
    pub index: usize,
    pub attempt: u32,
    pub session: u64,
    pub deadline_ms: u64,
}
#[derive(Debug)]
pub enum State<R> {
    Pending,
    Assigned(Lease),
    Completed(R),
    Failed,
}
#[derive(Debug)]
pub struct Entry<T, R> {
    pub task: T,
    pub attempts: u32,
    pub state: State<R>,
}
#[derive(Debug)]
pub struct Queue<T, R> {
    entries: Vec<Entry<T, R>>,
    limit: std::num::NonZeroU32,
}
impl<T, R> Queue<T, R> {
    pub fn new(tasks: impl IntoIterator<Item = T>, limit: std::num::NonZeroU32) -> Self {
        Self {
            entries: tasks
                .into_iter()
                .map(|task| Entry {
                    task,
                    attempts: 0,
                    state: State::Pending,
                })
                .collect(),
            limit,
        }
    }
    pub fn entries(&self) -> &[Entry<T, R>] {
        &self.entries
    }
    pub fn pending(&self) -> impl Iterator<Item = (usize, &T)> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| matches!(e.state, State::Pending))
            .map(|(i, e)| (i, &e.task))
    }
    pub fn in_flight(&self, session: Option<u64>) -> usize {
        self.entries
            .iter()
            .filter(
                |e| matches!(e.state,State::Assigned(l) if session.is_none_or(|id|id==l.session)),
            )
            .count()
    }
    pub fn claim(&mut self, session: u64, deadline_ms: u64) -> Option<Lease> {
        let index = self.pending().next()?.0;
        let entry = &mut self.entries[index];
        entry.attempts += 1;
        let lease = Lease {
            index,
            session,
            attempt: entry.attempts,
            deadline_ms,
        };
        entry.state = State::Assigned(lease);
        Some(lease)
    }
    /// Only the exact live lease may commit a result. Late results consume a retry.
    pub fn complete(&mut self, lease: Lease, now_ms: u64, result: R) -> bool {
        if now_ms >= lease.deadline_ms {
            self.release(lease, true);
            return false;
        }
        let Some(e) = self.entries.get_mut(lease.index) else {
            return false;
        };
        if !matches!(e.state,State::Assigned(l) if l==lease) {
            return false;
        }
        e.state = State::Completed(result);
        true
    }
    pub fn release(&mut self, lease: Lease, retry: bool) -> bool {
        let Some(e) = self.entries.get_mut(lease.index) else {
            return false;
        };
        if !matches!(e.state,State::Assigned(l) if l==lease) {
            return false;
        }
        e.state = if retry && e.attempts < self.limit.get() {
            State::Pending
        } else {
            State::Failed
        };
        true
    }
    pub fn disconnect(&mut self, session: u64) {
        for i in 0..self.entries.len() {
            if let State::Assigned(l) = self.entries[i].state
                && l.session == session
            {
                self.release(l, true);
            }
        }
    }
    pub fn finished(&self) -> bool {
        self.entries
            .iter()
            .all(|e| matches!(e.state, State::Completed(_) | State::Failed))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ownership_and_retries() {
        let mut q = Queue::new(["a", "b", "c"], 3.try_into().unwrap());
        let first = q.claim(1, 10).unwrap();
        let second = q.claim(2, 10).unwrap();
        assert_eq!(q.in_flight(None), 2);
        assert!(!q.complete(
            Lease {
                session: 2,
                ..first
            },
            1,
            1
        ));
        q.disconnect(1);
        assert_eq!(q.pending().map(|(_, t)| *t).collect::<Vec<_>>(), ["a", "c"]);
        let retry = q.claim(2, 15).unwrap();
        assert!(!q.complete(first, 2, 1));
        assert!(q.complete(second, 3, 2));
        assert!(!q.complete(second, 4, 3));
        assert!(!q.complete(retry, 15, 3));
        let last = q.claim(2, 25).unwrap();
        assert_eq!(last.attempt, 3);
        assert!(!q.release(retry, true));
        q.disconnect(2);
        assert!(matches!(q.entries()[0].state, State::Failed));
        let c = q.claim(3, 30).unwrap();
        assert!(q.release(c, false));
        assert!(q.finished());
        assert!(q.claim(3, 50).is_none());
    }
}
