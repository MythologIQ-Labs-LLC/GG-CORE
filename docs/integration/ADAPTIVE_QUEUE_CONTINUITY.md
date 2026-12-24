# Adaptive queue continuity

This successor preserves the explicit model-ID contract. It does not implement
a logical adaptive alias or consent to substituting one model for another.

- All four enqueue lanes participate in a shared admission barrier.
- Production workers hold shared dispatch ownership from dequeue through
  completion. A switch cannot take the barrier while work is dispatched.
- The automatic controller attempts exclusive ownership without waiting;
  it also checks all four queues for live requests naming the source model,
  and requires the resource ledger to report no active request.
- If pinned work blocks a downshift, pressure may be retained for one policy
  window, bound to the exact resident handle. All existing evidence and policy
  checks run again before a later attempt.
- New submissions during the exclusive transition get admission refusal, not
  model substitution. Streaming uses its existing queue-error path.
- Other accepted requests remain queued with their original deadlines.
- The detached switch supervisor owns the barrier until the coordinator
  finishes, including rollback; ordinary operator-requested switches are
  unchanged. The native admission fence remains authoritative.

## Compatibility and qualification

The new public QueueError variant is additive on the wire but can affect
exhaustive Rust matches. Review under #112. The transition temporarily pauses
all dispatch and intake, including unrelated requests. It is intentionally
conservative and can defer a downshift indefinitely under sustained work.
No uninterrupted logical-service routing or latency guarantee is claimed.
The existing native release, rollback and shutdown obligations remain.

Source candidate only: tests cover the four queue lanes, dispatch ownership,
refusal and release, deferred-pressure expiry and instance identity. Compile
and run these plus worker wake/shutdown, real-model switch, queue deadline
and abort/rollback races before acceptance.

## Idle escalation recheck (source-only remediation)

An escalation requires no live pending work in any of the four lanes at
exclusive-barrier acquisition, not merely an earlier idle snapshot. Downshift
retains the outgoing-model-only pinned-work rule. Cancelled or expired queued
work is ignored, as before. The existing active-work and lifecycle fences
remain mandatory. Source regressions distinguish all four live lanes from
cancelled/expired work and distinguish escalation from downshift.

Compile, fmt, regression execution and independent review are NOT RUN on this
successor. Do not infer qualification from predecessor evidence.

## 2026-12-04 model-free evidence

The historical NOT RUN statements above predate execution. On `01e2770`,
[Linux run 47407976500](https://github.com/MythologIQ-Labs-LLC/GG-CORE/actions/runs/47407976500)
reported all four queue-switch tests and all three queue-pressure tests
passing, including live/expired/cancelled work, ownership and refusal.
The corrected formatting/import successor `cc6994c` passed targeted lint
and source identity in [run 47413918733](https://github.com/MythologIQ-Labs-LLC/GG-CORE/actions/runs/47413918733).
Real-model switching, installed deadline/rollback races, independent review
and release acceptance remain outstanding. No model substitution is implied.
