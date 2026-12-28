//! Synthetic tensors exercise the ONNX embedding pooling shape boundary.
//! No graph, model weights, or tokenizer fixture is required.

use super::*;

fn expect_shape_refusal(hidden: &Tensor, mask: &Tensor) {
    assert!(
        matches!(
            masked_mean_pool(hidden, mask),
            Err(InferenceError::ModelError(message)) if message.contains("matching attention mask")
        ),
        "malformed hidden state or mask must be rejected before broadcasting"
    );
}

#[test]
fn missing_token_rows_must_not_be_broadcast_into_a_valid_embedding() {
    let device = Device::Cpu;
    let mask = Tensor::from_vec(vec![1i64, 1, 1], (1, 3), &device).unwrap();
    // The old broadcast would repeat [3, 4] across the three mask positions
    // and pool to a success-shaped vector despite missing two hidden rows.
    let hidden = Tensor::from_vec(vec![3.0f32, 4.0], (1, 1, 2), &device).unwrap();
    expect_shape_refusal(&hidden, &mask);
}

#[test]
fn missing_batch_axis_must_not_be_synthesized_by_broadcasting() {
    let device = Device::Cpu;
    let mask = Tensor::from_vec(vec![1i64, 1, 1], (1, 3), &device).unwrap();
    let hidden = Tensor::from_vec(vec![1.0f32; 6], (3, 2), &device).unwrap();
    expect_shape_refusal(&hidden, &mask);
}

#[test]
fn single_mask_position_must_not_be_broadcast_across_hidden_rows() {
    let device = Device::Cpu;
    let mask = Tensor::from_vec(vec![1i64], (1, 1), &device).unwrap();
    let hidden = Tensor::from_vec(vec![1.0f32; 6], (1, 3, 2), &device).unwrap();
    expect_shape_refusal(&hidden, &mask);
}

#[test]
fn aligned_dynamic_sequence_and_padding_preserve_masked_mean() {
    let device = Device::Cpu;
    let hidden = Tensor::from_vec(
        vec![1.0f32, 2.0, 3.0, 4.0, 100.0, 200.0],
        (1, 3, 2),
        &device,
    )
    .unwrap();
    let mask = Tensor::from_vec(vec![1i64, 1, 0], (1, 3), &device).unwrap();
    let pooled = masked_mean_pool(&hidden, &mask).unwrap();
    assert_eq!(pooled.dims(), &[2]);
    assert_eq!(pooled.to_vec1::<f32>().unwrap(), vec![2.0, 3.0]);
}

#[test]
fn legitimate_one_token_one_dimension_remains_supported() {
    let device = Device::Cpu;
    let hidden = Tensor::from_vec(vec![5.0f32], (1, 1, 1), &device).unwrap();
    let mask = Tensor::from_vec(vec![1i64], (1, 1), &device).unwrap();
    let pooled = masked_mean_pool(&hidden, &mask).unwrap();
    assert_eq!(pooled.dims(), &[1]);
    assert_eq!(pooled.to_vec1::<f32>().unwrap(), vec![5.0]);
}

#[test]
fn aligned_shape_requires_nonzero_axes_and_exact_single_batch() {
    for (hidden, mask) in [
        (vec![1, 0, 2], vec![1, 0]),
        (vec![1, 3, 0], vec![1, 3]),
        (vec![2, 3, 2], vec![2, 3]),
        (vec![1, 3, 2], vec![2, 3]),
        (vec![1, 3, 2], vec![3]),
        (vec![1, 3, 2], vec![1, 3, 1]),
    ] {
        assert!(
            !aligned_hidden_shape(&hidden, &mask),
            "{hidden:?}, {mask:?}"
        );
    }
    for seq in [1, 3, 128, 4096] {
        assert!(aligned_hidden_shape(&[1, seq, 384], &[1, seq]));
    }
}
