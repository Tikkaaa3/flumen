/// Where a block sits in its document. Compared byte-wise, exactly as SQLite
/// compares BLOBs, so `ORDER BY ord` on load equals the order in memory.
///
/// Never empty and never ending in `0x00`, so a key below any key always
/// exists and an insert never renumbers a neighbour.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct OrderKey(Vec<u8>);

impl OrderKey {
    /// Parses a key read from storage. `None` for an empty key or one that
    /// ends in a zero byte.
    pub fn from_bytes(bytes: Vec<u8>) -> Option<OrderKey> {
        (bytes.last().is_some_and(|last| *last != 0)).then_some(OrderKey(bytes))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// The key of the only block of a new document.
    pub(crate) fn first() -> OrderKey {
        OrderKey(vec![0x80])
    }

    /// A key strictly between `lo` and `hi`, where `None` is unbounded.
    pub(crate) fn between(lo: Option<&OrderKey>, hi: Option<&OrderKey>) -> OrderKey {
        debug_assert!(
            lo.zip(hi).is_none_or(|(lo, hi)| lo < hi),
            "between needs lo < hi"
        );
        let Some(lo) = lo else {
            return match hi {
                None => OrderKey::first(),
                Some(hi) => midpoint(&[], Some(&hi.0)),
            };
        };
        // Stepping the last byte keeps a run of Enters at 1 to 3 bytes, where
        // the midpoint alone would add a byte every few inserts.
        let mut stepped = lo.0.clone();
        match stepped.last_mut() {
            Some(last) if *last < 0xff => *last += 1,
            _ => stepped.push(0x01),
        }
        let stepped = OrderKey(stepped);
        if hi.is_none_or(|hi| stepped < *hi) {
            return stepped;
        }
        midpoint(&lo.0, hi.map(|hi| hi.0.as_slice()))
    }
}

/// Digits are 0 to 255. A missing `lo` digit counts as 0, and a missing `hi`
/// as 256, so the loop always ends once it is past the end of `lo`.
fn midpoint(lo: &[u8], mut hi: Option<&[u8]>) -> OrderKey {
    let mut out = vec![];
    for i in 0.. {
        let low = u16::from(lo.get(i).copied().unwrap_or(0));
        let high = hi.map_or(256, |hi| u16::from(hi[i]));
        if low == high {
            out.push(low as u8);
            continue;
        }
        let mid = (low + high) / 2;
        if mid > low {
            out.push(mid as u8);
            break;
        }
        out.push(low as u8);
        hi = None;
    }
    OrderKey(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(bytes: &[u8]) -> OrderKey {
        OrderKey::from_bytes(bytes.to_vec()).unwrap()
    }

    #[test]
    fn from_bytes_rejects_empty_keys_and_trailing_zeros() {
        assert_eq!(OrderKey::from_bytes(vec![]), None, "empty key");
        assert_eq!(
            OrderKey::from_bytes(vec![0x80, 0x00]),
            None,
            "trailing zero"
        );
        assert_eq!(
            OrderKey::from_bytes(vec![0x00, 0x80]).map(|k| k.as_bytes().to_vec()),
            Some(vec![0x00, 0x80]),
            "an inner zero is fine"
        );
    }

    #[test]
    fn between_picks_short_keys() {
        assert_eq!(OrderKey::between(None, None), key(&[0x80]), "first key");
        assert_eq!(
            OrderKey::between(Some(&key(&[0x80])), None),
            key(&[0x81]),
            "after the last key steps its last byte"
        );
        assert_eq!(
            OrderKey::between(Some(&key(&[0xff])), None),
            key(&[0xff, 0x01]),
            "a full last byte grows by one"
        );
        assert_eq!(
            OrderKey::between(None, Some(&key(&[0x80]))),
            key(&[0x40]),
            "before the first key halves it"
        );
        assert_eq!(
            OrderKey::between(None, Some(&key(&[0x01]))),
            key(&[0x00, 0x80]),
            "before the smallest one-byte key descends"
        );
        assert_eq!(
            OrderKey::between(Some(&key(&[0x85])), Some(&key(&[0x86]))),
            key(&[0x85, 0x80]),
            "between neighbours descends"
        );
        assert_eq!(
            OrderKey::between(Some(&key(&[0x80])), Some(&key(&[0x80, 0x00, 0x05]))),
            key(&[0x80, 0x00, 0x02]),
            "a zero digit in hi is crossed"
        );
    }

    #[test]
    fn a_run_of_enters_keeps_keys_short() {
        let mut last = OrderKey::first();
        for _ in 0..200 {
            last = OrderKey::between(Some(&last), None);
        }
        assert_eq!(last, key(&[0xff, 0x49]), "200 Enters at the end");

        let hi = key(&[0x86]);
        let mut last = key(&[0x85]);
        for _ in 0..200 {
            last = OrderKey::between(Some(&last), Some(&hi));
        }
        assert_eq!(last, key(&[0x85, 0xff, 0x48]), "200 Enters in the middle");
    }

    #[test]
    fn random_inserts_stay_strictly_increasing() {
        let mut rng = fastrand::Rng::with_seed(7);
        let mut keys = vec![OrderKey::first()];
        for _ in 0..10_000 {
            let at = rng.usize(0..=keys.len());
            let lo = at.checked_sub(1).map(|i| &keys[i]);
            let hi = keys.get(at);
            let new = OrderKey::between(lo, hi);
            assert_eq!(
                OrderKey::from_bytes(new.0.clone()).as_ref(),
                Some(&new),
                "{new:?} is a valid key"
            );
            assert!(lo.is_none_or(|lo| *lo < new), "{new:?} is above {lo:?}");
            assert!(hi.is_none_or(|hi| new < *hi), "{new:?} is below {hi:?}");
            keys.insert(at, new);
        }
        assert!(
            keys.windows(2).all(|pair| pair[0] < pair[1]),
            "10,000 keys strictly increase"
        );
        let longest = keys.iter().map(|k| k.0.len()).max();
        assert_eq!(longest, Some(10), "the longest of 10,000 random keys");
    }
}
