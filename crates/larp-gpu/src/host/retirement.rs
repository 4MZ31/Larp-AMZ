//! Partition under the retirement lock, drop only after unlocking.
//! Concurrent producers need not insert their fence tags in order.
pub(super) fn ready<T>(pending: &mut Vec<T>, done: impl Fn(&T) -> bool) -> Vec<T> {
    if pending.is_empty() {
        return Vec::new();
    }
    if crate::incident::baseline_022() {
        return rebuild(pending, done);
    }
    if pending.iter().all(&done) {
        return std::mem::take(pending);
    }
    // Leave the old allocation with the survivors. No allocation when the
    // fence covers nothing. extract_if preserves order in both groups.
    pending.extract_if(.., |entry| done(entry)).collect()
}

fn rebuild<T>(pending: &mut Vec<T>, done: impl Fn(&T) -> bool) -> Vec<T> {
    let (release, keep) = std::mem::take(pending).into_iter().partition(done);
    *pending = keep;
    release
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interleaved_tags_keep_both_orders_and_their_owners() {
        use std::sync::Arc;
        let token = Arc::new(());
        let mut pending = [9, 3, 5, 3, 8, 2].map(|n| (n, token.clone())).to_vec();
        let storage = pending.as_ptr();
        assert!(ready(&mut pending, |e| e.0 <= 1).is_empty());
        assert_eq!(storage, pending.as_ptr());
        let done = ready(&mut pending, |e| e.0 <= 3);
        assert_eq!(storage, pending.as_ptr());
        assert_eq!(done.iter().map(|e| e.0).collect::<Vec<_>>(), [3, 3, 2]);
        assert_eq!(Arc::strong_count(&token), 7);
        drop(done);
        assert_eq!(Arc::strong_count(&token), 4);
        let done = ready(&mut pending, |e| e.0 <= 9);
        assert_eq!(storage, done.as_ptr());
        assert_eq!(done.iter().map(|e| e.0).collect::<Vec<_>>(), [9, 5, 8]);
        assert!(pending.is_empty());
        drop(done);
        assert_eq!(Arc::strong_count(&token), 1);
    }

    #[test]
    #[ignore = "isolated release timing"]
    fn measure_retirement() {
        use std::hint::black_box;
        use std::time::Instant;
        for advance in [0, 8, 256] {
            for turn in 0..6 {
                let mut pending = Vec::new();
                let mut elapsed = std::time::Duration::ZERO;
                for _ in 0..4000 {
                    pending.clear();
                    pending.extend((1..=256u64).map(|i| (i, [i; 3])));
                    let completed = |e: &(u64, [u64; 3])| e.0 <= advance;
                    let begin = Instant::now();
                    let done = if turn % 2 == 0 {
                        rebuild(black_box(&mut pending), completed)
                    } else {
                        ready(black_box(&mut pending), completed)
                    };
                    elapsed += begin.elapsed();
                    assert_eq!(black_box(done).len() as u64, advance);
                    assert_eq!(pending.len() as u64, 256 - advance);
                }
                println!("retirement done={advance} new={} ns={}", turn % 2, elapsed.as_nanos()/4000);
            }
        }
    }
}
