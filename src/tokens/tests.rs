//! Check the accounting rules against independently generated usage, including
//! omissions that break a class baseline without making that class zero.
use super::*;
mod allocations;

const TOTAL: u8 = 1;
const INPUT: u8 = 2;
const OUTPUT: u8 = 4;
const CACHED: u8 = 8;
const REASONING: u8 = 16;
const PARENTS: u8 = TOTAL | INPUT | OUTPUT;
const ALL: u8 = PARENTS | CACHED | REASONING;

// Each step has 7 ordinary input, 3 cache reads, 4 visible output, 2
// reasoning and 1 additional reported token. A mask hides observations.
fn reading(step: u64, mask: u8) -> Totals {
    let show = |bit: u8, n: u64| (mask & bit != 0).then_some(n * step);
    Totals {
        total_tokens: show(TOTAL, 17),
        input_tokens: show(INPUT, 10),
        output_tokens: show(OUTPUT, 6),
        cached_input_tokens: show(CACHED, 3),
        reasoning_output_tokens: show(REASONING, 2),
        cache_write_input_tokens: Some(0),
    }
}

#[test]
fn every_partial_snapshot_preserves_disjoint_usage() {
    let masks = (1..=ALL).filter(|mask| mask & PARENTS != 0);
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
                    let input = measured(INPUT);
                    let output = measured(OUTPUT);
                    let expected = Tokens {
                        input: measured(INPUT | CACHED).then_some(7),
                        cache_read: measured(INPUT | CACHED).then_some(3),
                        input_inclusive: (input && !measured(CACHED)).then_some(10),
                        output: measured(OUTPUT | REASONING).then_some(4),
                        reasoning: measured(OUTPUT | REASONING).then_some(2),
                        output_inclusive: (output && !measured(REASONING)).then_some(6),
                        reported: measured(TOTAL).then_some(17),
                        unclassified: measured(TOTAL)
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
    let full = reading(10, ALL);
    let cases = [
        (
            TOTAL,
            Totals {
                input_tokens: Some(145),
                output_tokens: None,
                ..reading(12, ALL)
            },
        ),
        (
            PARENTS,
            Totals {
                cached_input_tokens: Some(55),
                ..reading(12, ALL)
            },
        ),
        (
            PARENTS,
            Totals {
                reasoning_output_tokens: Some(38),
                ..reading(12, ALL)
            },
        ),
        (
            TOTAL,
            Totals {
                total_tokens: Some(196),
                ..reading(12, ALL)
            },
        ),
        (
            TOTAL,
            Totals {
                input_tokens: Some(140),
                ..reading(12, TOTAL | INPUT)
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
        let Ok(tokens) = resumed.advance(reading(12, ALL), None) else {
            panic!("rejected valid recovery after mask {mask}");
        };
        assert_eq!(tokens.accounted(), 17);
    }
}

fn credit(baseline: &mut Baseline, next: Totals) -> Option<u64> {
    baseline.advance(next, None).ok().map(|t| t.accounted())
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
    assert_eq!(credit(&mut baseline, output(30)), Some(0));
    assert_eq!(credit(&mut baseline, output(50)), Some(20));
    assert!(
        baseline.advance(total(119), None).is_err(),
        "20 new output cannot fit in a total increase of 19"
    );
    assert_eq!(credit(&mut baseline, total(120)), Some(0));
    assert_eq!(credit(&mut baseline, total(130)), Some(10));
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
    assert_eq!(credit(&mut baseline, point(max - 1)), Some(step));
    assert_eq!(credit(&mut baseline, point(max)), Some(1));
    assert!(point(max + 1).validate().is_err());
}

#[test]
fn only_observed_children_can_be_subtracted_from_a_parent_floor() {
    let mut baseline = Baseline::new(reading(1, ALL), None);
    // A second total gives no evidence of where the extra 17 went. It
    // would be wrong to subtract the old input and freeze a new residual.
    assert_eq!(credit(&mut baseline, reading(2, TOTAL)), Some(17));
    let restored = Totals {
        input_tokens: Some(27),
        cached_input_tokens: Some(20),
        total_tokens: Some(34),
        ..reading(1, ALL)
    };
    assert_eq!(credit(&mut baseline, restored), Some(0));
}

#[test]
fn hidden_output_constrains_nonconsecutive_reasoning_readings() {
    let output = |o| Totals {
        output_tokens: Some(o),
        ..Totals::default()
    };
    let reasoning = |n| Totals {
        input_tokens: Some(5),
        reasoning_output_tokens: Some(n),
        ..Totals::default()
    };
    let mut baseline = Baseline::new(output(100), None);
    // At least 80 visible output tokens. Reasoning appears, disappears
    // and then increases by 30 without a directly measurable increment.
    assert_eq!(credit(&mut baseline, reasoning(20)), Some(0));
    assert_eq!(
        credit(
            &mut baseline,
            Totals {
                input_tokens: Some(5),
                ..Totals::default()
            }
        ),
        Some(0)
    );
    assert_eq!(credit(&mut baseline, reasoning(50)), Some(0));
    let saved = serde_json::to_vec(&baseline).unwrap();
    let mut reopened = serde_json::from_slice(&saved).unwrap();
    assert_eq!(credit(&mut reopened, output(129)), None);
    assert_eq!(serde_json::to_vec(&reopened).unwrap(), saved);
    assert_eq!(credit(&mut reopened, output(130)), Some(0));
    assert_eq!(credit(&mut reopened, output(140)), Some(10));
}
