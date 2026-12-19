//! Check the accounting rules against independently generated usage, including
//! omissions that break a class baseline without making that class zero.
use super::*;

// Each step has 7 ordinary input, 3 cache reads, 4 visible output, 2
// reasoning and 1 additional reported token. A mask hides observations.
fn reading(step: u64, mask: u8) -> Totals {
    let show = |bit: u8, n: u64| (mask & bit != 0).then_some(n * step);
    Totals {
        total_tokens: show(1, 17),
        input_tokens: show(2, 10),
        output_tokens: show(4, 6),
        cached_input_tokens: show(8, 3),
        reasoning_output_tokens: show(16, 2),
        cache_write_input_tokens: Some(0),
    }
}

#[test]
fn every_partial_snapshot_preserves_disjoint_usage() {
    let masks = (1..32).filter(|mask| mask & 7 != 0);
    for first in masks.clone() {
        for second in masks.clone() {
            for third in masks.clone() {
                let mut baseline = Baseline::new(reading(1, first), None);
                for (step, old, new) in [(2, first, second), (3, second, third)] {
                    let shared = old & new;
                    let Ok(tokens) = baseline.advance(reading(step, new), None) else {
                        panic!("rejected valid masks {first}/{second}/{third} at step {step}")
                    };
                    let measured = |bits| shared & bits == bits;
                    let input = measured(2);
                    let output = measured(4);
                    let expected = Tokens {
                        input: measured(10).then_some(7),
                        cache_read: measured(10).then_some(3),
                        input_inclusive: (input && !measured(8)).then_some(10),
                        output: measured(20).then_some(4),
                        reasoning: measured(20).then_some(2),
                        output_inclusive: (output && !measured(16)).then_some(6),
                        reported: measured(1).then_some(17),
                        unclassified: measured(1)
                            .then_some(1 + 10 * u64::from(!input) + 6 * u64::from(!output)),
                        ..Tokens::default()
                    };
                    assert!(
                        tokens == expected,
                        "masks {first}/{second}/{third} at step {step}"
                    );
                }
            }
        }
    }
}

#[test]
fn missing_fields_never_clear_a_cumulative_constraint() {
    // Hold one reading back, then supply a plausible individual snapshot
    // which contradicts the earlier split. Retry from the same checkpoint.
    let full = reading(10, 31);
    let cases = [
        (
            1,
            Totals {
                input_tokens: Some(145),
                output_tokens: None,
                ..reading(12, 31)
            },
        ),
        (
            7,
            Totals {
                cached_input_tokens: Some(55),
                ..reading(12, 31)
            },
        ),
        (
            7,
            Totals {
                reasoning_output_tokens: Some(38),
                ..reading(12, 31)
            },
        ),
        (
            1,
            Totals {
                total_tokens: Some(196),
                ..reading(12, 31)
            },
        ),
        (
            1,
            Totals {
                input_tokens: Some(140),
                ..reading(12, 3)
            },
        ),
    ];
    for (mask, bad) in cases {
        assert!(bad.validate().is_ok());
        let mut baseline = Baseline::new(full, None);
        assert!(baseline.advance(reading(11, mask), None).is_ok());
        let saved = serde_json::to_vec(&baseline).unwrap();
        let mut resumed: Baseline = serde_json::from_slice(&saved).unwrap();
        assert!(
            matches!(
                resumed.advance(bad, None),
                Err(Failure::Excluded(Exclusion::InvalidTotal))
            ),
            "accepted impossible snapshot after mask {mask}"
        );
        assert_eq!(serde_json::to_vec(&resumed).unwrap(), saved);
        let Ok(tokens) = resumed.advance(reading(12, 31), None) else {
            panic!("rejected valid recovery after mask {mask}");
        };
        assert_eq!(tokens.accounted(), 17);
    }
}

#[test]
fn a_missing_parent_still_has_to_cover_measured_growth() {
    let total = |n| Totals {
        total_tokens: Some(n),
        ..Totals::default()
    };
    let output = |n| Totals {
        output_tokens: Some(n),
        ..Totals::default()
    };
    let mut baseline = Baseline::new(total(100), None);
    // No output can be charged until there are two comparable observations.
    assert_eq!(
        baseline
            .advance(output(30), None)
            .ok()
            .map(|t| t.accounted()),
        Some(0)
    );
    assert_eq!(
        baseline
            .advance(output(50), None)
            .ok()
            .map(|t| t.accounted()),
        Some(20)
    );
    assert!(
        baseline.advance(total(119), None).is_err(),
        "20 new output cannot fit in a total increase of 19"
    );
    assert_eq!(
        baseline
            .advance(total(120), None)
            .ok()
            .map(|t| t.accounted()),
        Some(0)
    );
    assert_eq!(
        baseline
            .advance(total(130), None)
            .ok()
            .map(|t| t.accounted()),
        Some(10)
    );
}

#[test]
fn large_totals_accept_only_representable_increments() {
    let max = i64::MAX as u64;
    let step = u64::from(u32::MAX);
    let point = |n| Totals {
        output_tokens: Some(n),
        total_tokens: Some(n),
        ..Totals::default()
    };
    let mut baseline = Baseline::new(point(max - step - 1), None);
    assert!(
        baseline.advance(point(max), None).is_err(),
        "jump exceeds the per-interval limit"
    );
    assert_eq!(
        baseline
            .advance(point(max - 1), None)
            .ok()
            .map(|t| t.accounted()),
        Some(step)
    );
    assert_eq!(
        baseline
            .advance(point(max), None)
            .ok()
            .map(|t| t.accounted()),
        Some(1)
    );
    assert!(point(max + 1).validate().is_err());
}
