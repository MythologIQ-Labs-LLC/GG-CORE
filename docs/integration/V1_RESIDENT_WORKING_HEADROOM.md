# #50: resident working-memory headroom in advisory selection

Baseline: b028b02feea667549655c631539b245114c65abc. L2 advisory resource assessment, isolated draft.

Why: the shared budget counts resident weights and request working reservations. The hardware-aware selector currently exempts a ready resident from *all* headroom checks, even when a known budget cannot accommodate the next request. Its existing zero-headroom regression codifies that overly broad exemption.

Scope: charge only the measured additional working bytes to a resident proposal, and both weights and working bytes to a cold proposal, if known. Preserve existing advisory resident proposals when no headroom observation exists, and cold refusal on unknown headroom. This is not an allocation, physical memory estimate, current lifecycle verification, or dispatch authorization. No changes to canonical admission, lifecycle, wire/public type shape, dependencies, or permission/quality logic. The separate per-request operator ceiling and concurrency/actual working-set checks still belong to canonical admission.

Scoped adversarial design review: preserve pins and quality checks before memory evaluation; reuse checked arithmetic and existing refusal codes; do not double-charge already-accounted weights. Test zero, one byte below, exactly sufficient resident headroom, cold refusal with feasible resident, actual shared reservations and release; assert no reservation is made by selection. Existing no-hardware and unknown-resident behavior stays intact. Synthetic offer measurements are not real qualification. Separate governance review and exact-head CI required before integration; no Claude-branch changes.
