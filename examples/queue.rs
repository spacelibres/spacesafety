use spacesafety::queue::{Queue, State};

fn main() {
    let mut queue = Queue::new([(55404_u32, 55764_u32)], 3.try_into().unwrap());
    let first = queue.claim(1, 60_000).unwrap();
    queue.disconnect(1);
    let next = queue.claim(2, 70_000).unwrap();
    assert!(!queue.complete(first, 11_000, "late"));
    assert!(queue.complete(next, 12_000, "ok"));
    assert!(matches!(queue.entries()[0].state, State::Completed("ok")));
}
