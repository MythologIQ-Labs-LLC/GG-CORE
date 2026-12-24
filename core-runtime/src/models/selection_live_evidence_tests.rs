//! Live evidence applies only when every daemon identity matches exactly.

use super::*;
use crate::models::evidence_test_fixtures::{catalog, fill, text_workload, RecordSpec};

const GGUF: BackendKind = BackendKind::Gguf;
const CPU: ExecutionTarget = ExecutionTarget::Cpu;

fn live<'a>(a: &'a str, r: &'a str, e: &'a str) -> LiveIdentity<'a> {
    LiveIdentity {
        artifact_set_sha256: Some(a),
        runtime_sha256: Some(r),
        environment_sha256: Some(e),
    }
}

#[test]
fn every_matching_identity_finds_the_record() {
    let workload = text_workload();
    let catalog = catalog(&[RecordSpec::new('a', 9_000, 100)], &workload);
    let (a, r, e) = (fill('a'), fill('b'), fill('c'));
    let record = catalog
        .lookup_live(&live(&a, &r, &e), &workload, GGUF, CPU)
        .expect("exact match");
    assert_eq!(record.quality_bps, 9_000);
}

#[test]
fn any_mismatched_identity_finds_nothing() {
    let workload = text_workload();
    let catalog = catalog(&[RecordSpec::new('a', 9_000, 100)], &workload);
    let (a, r, e, x) = (fill('a'), fill('b'), fill('c'), fill('f'));
    for identity in [live(&x, &r, &e), live(&a, &x, &e), live(&a, &r, &x)] {
        assert!(catalog
            .lookup_live(&identity, &workload, GGUF, CPU)
            .is_none());
    }
    let real = live(&a, &r, &e);
    assert!(catalog
        .lookup_live(&real, &workload, BackendKind::Onnx, CPU)
        .is_none());
}

#[test]
fn any_unknown_identity_means_no_key_and_no_evidence() {
    let workload = text_workload();
    let catalog = catalog(&[RecordSpec::new('a', 9_000, 100)], &workload);
    let (a, r, e) = (fill('a'), fill('b'), fill('c'));
    let complete = live(&a, &r, &e);
    let missing = [
        LiveIdentity {
            artifact_set_sha256: None,
            ..complete
        },
        LiveIdentity {
            runtime_sha256: None,
            ..complete
        },
        LiveIdentity {
            environment_sha256: None,
            ..complete
        },
    ];
    for identity in missing {
        assert!(identity.key(&workload, GGUF, CPU).is_none());
        assert!(catalog
            .lookup_live(&identity, &workload, GGUF, CPU)
            .is_none());
    }
}
