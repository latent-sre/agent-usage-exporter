//! A bounded, independent model. Give up to three tokens to five disjoint
//! buckets, then hide arbitrary counters. Each bit denotes one possible split.
use super::{ALL, Baseline, PARENTS, Totals};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

type Split = [u64; 5];
type Reading = [Option<u64>; 5];

fn splits() -> Vec<Split> {
    let mut states = BTreeSet::from([[0; 5]]);
    for _ in 0..3 {
        for state in states.clone() {
            for bucket in 0..5 {
                let mut next = state;
                next[bucket] += 1;
                states.insert(next);
            }
        }
    }
    states.into_iter().collect()
}

fn readings(states: &[Split]) -> BTreeMap<Reading, u64> {
    let mut rows = BTreeMap::new();
    for (bit, &[ordinary, cached, visible, reasoning, other]) in states.iter().enumerate() {
        let input = ordinary + cached;
        let output = visible + reasoning;
        let full = [input + output + other, input, output, cached, reasoning];
        for mask in (1..=ALL).filter(|m| m & PARENTS != 0) {
            let row = std::array::from_fn(|i| (mask & (1 << i) != 0).then_some(full[i]));
            *rows.entry(row).or_default() |= 1 << bit;
        }
    }
    rows
}

fn point([total, input, output, cache, reasoning]: Reading) -> Totals {
    Totals {
        total_tokens: total,
        input_tokens: input,
        output_tokens: output,
        cached_input_tokens: cache,
        reasoning_output_tokens: reasoning,
        cache_write_input_tokens: Some(0),
    }
}

fn measured(previous: Reading, current: Reading) -> u64 {
    if let (Some(start), Some(end)) = (previous[0], current[0]) {
        return end - start;
    }
    [1, 2]
        .into_iter()
        .filter_map(|i| Some(current[i]? - previous[i]?))
        .sum()
}

#[test]
fn sparse_histories_agree_with_possible_token_allocations() {
    let states = splits();
    assert_eq!(states.len(), 56);
    let rows = readings(&states);
    // A future reading can only increase each independent bucket. Precompute
    // the set of all continuations, without using any exporter arithmetic.
    let mut later = [0u64; 56];
    for (i, start) in states.iter().enumerate() {
        for (j, end) in states.iter().enumerate() {
            if start.iter().zip(end).all(|(a, b)| a <= b) {
                later[i] |= 1 << j;
            }
        }
    }

    // Try every next reading from one shortest history per reachable set.
    let mut seen = BTreeSet::new();
    let mut queue = VecDeque::from([(later[0], Vec::<Reading>::new(), None::<Baseline>)]);
    while let Some((possible, path, baseline)) = queue.pop_front() {
        for (&reading, &matches) in &rows {
            let mut compatible = possible & matches;
            // Without an explicit total, the real continuation could require
            // more tokens than the model contains. Only assert proven outcomes.
            if compatible == 0 && reading[0].is_none() {
                continue;
            }
            let snapshot = point(reading);
            let next = if let Some(mut reader) = baseline {
                let result = reader.advance(snapshot, None);
                assert_eq!(
                    result.is_ok(),
                    compatible != 0,
                    "history {path:?}, next {reading:?}"
                );
                let Ok(tokens) = result else { continue };
                assert_eq!(
                    tokens.accounted(),
                    measured(*path.last().unwrap(), reading),
                    "history {path:?}, next {reading:?}"
                );
                reader
            } else {
                Baseline::new(snapshot, None)
            };
            let mut reachable = 0;
            while compatible != 0 {
                reachable |= later[compatible.trailing_zeros() as usize];
                compatible &= compatible - 1;
            }
            if seen.insert(reachable) {
                let mut history = path.clone();
                history.push(reading);
                let bytes = serde_json::to_vec(&next).unwrap();
                let resumed = serde_json::from_slice(&bytes).unwrap();
                queue.push_back((reachable, history, Some(resumed)));
            }
        }
    }
    assert_eq!(seen.len(), 909, "unexpected change in model coverage");
}

#[test]
fn disjoint_pairs_can_force_an_uncached_token() {
    // At two tokens all usage is input or output. The very first token
    // was neither cached nor reasoning, so at least one is uncached or
    // visible. At three, uncached + other = 1. At four, visible + other = 1.
    // Hence uncached >= visible, and together they must still account for one.
    let mut reader = Baseline::new(point([Some(1), None, None, Some(0), Some(0)]), None);
    for row in [
        [Some(2), Some(1), Some(1), None, None],
        [Some(3), None, Some(1), Some(1), None],
        [Some(4), Some(2), None, None, Some(1)],
    ] {
        assert!(reader.advance(point(row), None).is_ok(), "reading {row:?}");
    }
    let next = |cache| point([Some(5), Some(2), Some(2), Some(cache), Some(1)]);
    assert!(
        reader.advance(next(2), None).is_err(),
        "would erase uncached input"
    );
    assert_eq!(super::credit(&mut reader, next(1)), Some(1));
}
