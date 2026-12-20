"""Read one private exporter JSON report on stdin. Print only counts and verdicts."""
import json
import math
import sys


def require(condition):
    if not condition:
        raise ValueError


def count(value):
    require(type(value) is int and value >= 0)
    return value


def forecast(report):
    require(report["scope"] == "local" and isinstance(report["meters"], list))
    if report["invalid_rows"] or report["incomplete_tail"]:
        return "Repair invalid rows or wait for the current append before evaluating.", False
    summary = []
    supported = bool(report["meters"])
    for index, meter in enumerate(report["meters"], 1):
        test = meter["backtest"]
        excluded = sum(count(n) for n in test["excluded"].values())
        windows = count(test["recent"]["windows"])
        require(windows == test["same_weekday_utc"]["windows"])
        # The latest window may still be open.
        require(count(meter["independent_windows"]) - windows - excluded in (0, 1))
        summary.append(f"Meter {index}  eligible={windows} excluded={excluded}")
        for method in ("recent", "same_weekday_utc"):
            score = test[method]
            issued = windows - count(score["withheld"])
            false = count(score["false_warnings"])
            missed = count(score["missed_exhaustions"])
            timed = count(score["timed"])
            error = count(score["absolute_error_seconds"])
            require(timed + false + missed <= issued and (timed or not error))
            supported &= issued > 0
            mae = f"{error / timed:.1f}" if timed else "unknown"
            summary.append(f"  {method}  issued={issued} timed={timed} "
                           f"false_warnings={false} missed_exhaustions={missed} "
                           f"mean_absolute_seconds={mae}")
            if "calibration" in test:
                data = test["calibration"][method]
                warned = timed + false
                quiet = issued - warned
                tested = max(warned - 1, 0) + max(quiet - 1, 0)
                require(count(data["tested"]) == tested)
                for decision, n, exhausted in [("warning", warned, timed), ("no_warning", quiet, missed)]:
                    bucket = data[decision]
                    require(count(bucket["windows"]) == n and count(bucket["exhausted"]) == exhausted)
                    if n:
                        require(abs(bucket["rate"] - exhausted / n) < 1e-6)
                        require(abs(bucket["next_probability"] - (exhausted + 1) / (n + 2)) < 1e-6)
                        lo, hi = bucket["wilson_95"]
                        require(0 <= lo <= bucket["rate"] <= hi <= 1)
                    else:
                        require(all(bucket[key] is None for key in ("rate", "next_probability", "wilson_95")))
                for key in ("brier", "binary_brier"):
                    value = data[key]
                    require((type(value) in (float, int) and 0 <= value <= 1) if tested else value is None)
                summary.append(f"    warned={warned} quiet={quiet} tested={tested} "
                               f"brier={data['brier']} binary_brier={data['binary_brier']}")
    if not supported:
        summary.append("Insufficient observations to score both methods on every meter.")
    return "\n".join(summary), supported


def statement(report):
    bill, usage = report["financial"], report["total"]
    require(bill["currency"] == "USD" and bill["source"] == "operator_statement")
    require(bill["cash_savings_established"] is False)
    # Keep exact integers, even for totals beyond JavaScript's safe range.
    for field in ("events", "tokens", "unpriced_tokens", "incomplete_events"):
        require(count(usage[field]) == sum(count(g["usage"][field]) for g in report["groups"]))
    amounts = [bill[f"{k}_nano_usd"] for k in ("charges", "subscriptions", "credits")]
    net = bill["net_nano_usd"]
    if None in amounts:
        require(net is None and "incomplete_statement" in bill["comparison_gaps"])
    else:
        charges, subscriptions, credits = map(count, amounts)
        require(type(net) is int and net == charges + subscriptions - credits)
    point = bill["estimate_minus_net_nano_usd"]
    low, high = bill["difference_min_nano_usd"], bill["difference_max_nano_usd"]
    ratio = bill["estimate_to_net_ratio"]
    if bill["comparison_gaps"]:
        require(point is None and low is None and high is None and ratio is None)
        return "Comparison withheld. Review financial.comparison_gaps locally.", False
    require(bill["period_ended"] and bill["scans_after_period"] and bill["all_scans_complete"])
    require(bill["scanner_evidence_available"] and not bill["unsettled_usage"])
    require(not any((usage["incomplete_events"], usage["unpriced_tokens"], report["unknown_time"],
                     report["conflicts"], report["deleted"], bill["unresolved_baselines"],
                     bill["disputed_or_undated_suppressions"])))
    estimate = sum(count(g["usage"]["estimated_nano_usd"]) for g in report["groups"]
                   if g["usage"]["estimated_nano_usd"] is not None)
    require(estimate == count(usage["estimated_nano_usd"]) if usage["estimated_nano_usd"] is not None
            else estimate == usage["tokens"] == 0)
    if count(bill["uncertain_intervals"]):
        require(point is None and ratio is None and type(low) is int and type(high) is int)
        require(-net <= low <= estimate - net <= high)
        return "Range encloses the completion-time estimate. No point comparison.", False
    require(low is None and high is None and usage["estimated_nano_usd"] is not None)
    require(type(point) is int and point == estimate - net)
    if net > 0:
        require(type(ratio) in (float, int) and math.isclose(ratio, estimate / net, rel_tol=1e-14))
    else:
        require(ratio is None)
    return "Point arithmetic reconciled. Confirm period, scope, prices and invoice independently.", True


if __name__ == "__main__":
    try:
        data = json.load(sys.stdin)
        require(isinstance(data, dict) and ("meters" in data) != ("financial" in data))
        message, complete = (forecast if "meters" in data else statement)(data)
    except (ValueError, KeyError, TypeError, AttributeError, OverflowError, RecursionError):
        sys.exit("Invalid or inconsistent report. Check the original locally.")
    print(message)
    sys.exit(0 if complete else 2)
