//! Model-free regression for bounded adaptive binding attempt memory.
use super::*;

#[test]
fn repeated_resident_does_not_retry_and_new_handles_replace_history() {
    let mut state = ExecutorState::new(Instant::now());
    for id in 1..=10_000 {
        let handle = ModelHandle::new(id);
        assert!(state.begin_binding(handle));
        assert!(!state.begin_binding(handle));
        assert_eq!(state.bind_attempted, Some(handle));
    }
    // Revisiting an old handle can only trigger fresh verification, not reuse
    // a prior decision or retain a lifetime history of attempted handles.
    assert!(state.begin_binding(ModelHandle::new(1)));
    assert!(!state.begin_binding(ModelHandle::new(1)));
}
