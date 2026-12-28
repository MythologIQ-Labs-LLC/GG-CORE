"""Necessary payload bounds for whole-expert SSD -> RAM -> GPU research.

This is not an allocator, a fit estimator, or a native admission decision.
Cache replay can count traffic even when the corresponding payload cannot
fit. Keep these bounds separate from logical replay counters.
"""
from __future__ import annotations


def envelope(sizes, steps, gpu, host, reserve):
    """Bound equal-size extents under a hypothetical whole-expert path.

    Caller provides validated, canonical route steps and remaining expert
    budgets (after shared weights, KV, context, runtime and headroom). The
    reserve is held independently in each tier; it is not a shared pool.
    """
    if not sizes or not steps or min(gpu, host) <= 0 or not 0 <= reserve <= min(gpu, host):
        raise ValueError("invalid capacity envelope")
    total = {"gpu": gpu, "host": host}
    unreserved = {tier: value - reserve for tier, value in total.items()}
    largest = max(sizes.values())
    max_selected = 0
    max_route = 0
    # A row is a complete set of chosen experts for one routed layer at one
    # generated position. A fused path may require all simultaneously;
    # sequential execution requires at least the largest whole payload.
    counts = {
        tier: {
            "declared_experts_exceed_total": sum(n > total[tier] for n in sizes.values()),
            "declared_experts_exceed_unreserved": sum(n > unreserved[tier] for n in sizes.values()),
            "route_rows_exceed_total_single": 0,
            "route_rows_exceed_unreserved_single": 0,
            "route_rows_exceed_unreserved_full_set": 0,
        }
        for tier in total
    }
    for step in steps:
        payloads = [sizes[k] for k in step.experts]
        largest_selected, full_set = max(payloads), sum(payloads)
        max_selected = max(max_selected, largest_selected)
        max_route = max(max_route, full_set)
        for tier, c in counts.items():
            c["route_rows_exceed_total_single"] += largest_selected > total[tier]
            c["route_rows_exceed_unreserved_single"] += largest_selected > unreserved[tier]
            c["route_rows_exceed_unreserved_full_set"] += full_set > unreserved[tier]

    def any_count(key):
        return any(c[key] for c in counts.values())

    if any_count("route_rows_exceed_total_single"):
        verdict = "OBSERVED_WHOLE_EXPERT_EXCEEDS_TOTAL"
    elif any_count("declared_experts_exceed_total"):
        verdict = "UNOBSERVED_INVENTORY_NOT_FULLY_COVERED"
    elif any_count("route_rows_exceed_unreserved_single"):
        verdict = "DEMAND_REQUIRES_RESERVE_RECLAIM_OR_DIFFERENT_EXECUTION"
    elif any_count("declared_experts_exceed_unreserved"):
        verdict = "INVENTORY_REQUIRES_RESERVE_RECLAIM_OR_DIFFERENT_EXECUTION"
    elif any_count("route_rows_exceed_unreserved_full_set"):
        verdict = "FULL_ROUTE_REQUIRES_SERIALIZATION_OR_MORE_CAPACITY"
    else:
        verdict = "NO_PAYLOAD_BOUND_VIOLATION_OBSERVED"

    return {
        "classification": "NECESSARY_PAYLOAD_BOUNDS_ONLY",
        "verdict": verdict,
        "assumption": "whole expert passes through host and device; equal tier byte sizes",
        "route_scope": "all imported rows including calibration; one routed layer per row",
        "declared_experts": len(sizes),
        "route_rows": len(steps),
        "largest_declared_expert_bytes": largest,
        "largest_observed_expert_bytes": max_selected,
        "largest_observed_full_route_bytes": max_route,
        "tier_total_expert_bytes": total,
        "tier_unreserved_expert_bytes": unreserved,
        "staging_reservation_each_tier_bytes": reserve,
        "per_tier_violations": counts,
        "native_fit": "NOT_VERIFIED",
        "excluded": ["live cache pins and transfer overlap", "allocator alignment and repacking",
                     "shared weights and KV/context/runtime headroom", "actual kernel schedule",
                     "physical device capacity, CPU fallback and partial-expert streaming"],
    }
