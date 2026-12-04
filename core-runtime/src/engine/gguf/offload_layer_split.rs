//! Explicit layer placement matching the pinned llama.cpp native split rule.
//! Every device retains the full context/staging allowance. Unrecognized
//! non-layer tensors are charged on every device, never assigned optimistically.
//! This is projection, not proof of native allocation high-water behavior.
use super::*;

fn cumulative(shares: &[f32]) -> Option<Vec<f32>> {
    if shares.is_empty() || shares.iter().any(|v| !v.is_finite() || *v <= 0.0) {
        return None;
    }
    let mut sum = 0.0_f32;
    let mut points = Vec::with_capacity(shares.len());
    for &share in shares {
        sum += share;
        points.push(sum);
    }
    if !sum.is_finite() {
        return None;
    }
    for point in &mut points {
        *point /= sum;
    }
    // Rounding must not silently erase a device's share.
    if points[0] <= 0.0 || points.windows(2).any(|p| p[0] >= p[1]) {
        return None;
    }
    Some(points)
}

fn destination(layer: u64, p: &Placement, points: &[f32]) -> Option<usize> {
    let total = u64::from(p.n_layer) + 1;
    let active = total.min(u64::from(p.n_gpu_layers));
    let first = total - active;
    if active == 0 || layer < first || layer >= total {
        return None;
    }
    // Native: upper_bound(cumulative_normalized, float(il-start)/active).
    let fraction = (layer - first) as f32 / active as f32;
    points.iter().position(|point| *point > fraction)
}

pub(in crate::engine::gguf) fn project_split_demand(
    tensors: &[TensorExtent],
    placement: &Placement,
    shares: &[f32],
    slot_bytes: usize,
) -> Option<Vec<usize>> {
    if placement.n_gpu_layers == 0
        || placement.n_layer == 0
        || slot_bytes == 0
        || slot_bytes == usize::MAX
    {
        return None;
    }
    let points = cumulative(shares)?;
    let mut demand = vec![slot_bytes; shares.len()];
    for tensor in tensors {
        let r = role(&tensor.name);
        if !on_device(r, placement)
            || (placement.moe_experts == MoeExpertPlacement::Cpu && is_expert_tensor(&tensor.name))
        {
            continue;
        }
        let bytes = usize::try_from(tensor.bytes).ok()?;
        match r {
            Role::Layer(layer) if layer < u64::from(placement.n_layer) => {
                let i = destination(layer, placement, &points)?;
                demand[i] = demand[i].checked_add(bytes)?;
            }
            // Only explicit output weight has an unambiguous output role.
            Role::Output if tensor.name == OUTPUT_WEIGHT => {
                let i = destination(u64::from(placement.n_layer), placement, &points)?;
                demand[i] = demand[i].checked_add(bytes)?;
            }
            _ => {
                for value in &mut demand {
                    *value = value.checked_add(bytes)?;
                }
            }
        }
    }
    let tied = usize::try_from(tied_output(tensors)).ok()?;
    let output = destination(u64::from(placement.n_layer), placement, &points)?;
    demand[output] = demand[output].checked_add(tied)?;
    demand.iter().all(|n| *n < usize::MAX).then_some(demand)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tensor(name: &str, bytes: u64) -> TensorExtent {
        TensorExtent {
            name: name.into(),
            bytes,
        }
    }

    fn placement(layers: u32) -> Placement {
        Placement {
            n_layer: 3,
            n_gpu_layers: layers,
            moe_experts: MoeExpertPlacement::Gpu,
        }
    }

    #[test]
    fn exact_native_layer_boundary_and_ambiguous_charge() {
        let tensors = vec![
            tensor("blk.0.attn_q.weight", 100),
            tensor("blk.1.attn_q.weight", 100),
            tensor("blk.2.attn_q.weight", 100),
            tensor("output.weight", 60),
            tensor("rope_freqs.weight", 10),
        ];
        assert_eq!(
            project_split_demand(&tensors, &placement(4), &[1.0, 1.0], 20),
            Some(vec![230, 190])
        );
        // Partial offload: layer 2 and output only, same native rule.
        assert_eq!(
            project_split_demand(&tensors, &placement(2), &[1.0, 1.0], 20),
            Some(vec![130, 90])
        );
        assert_eq!(
            project_split_demand(&tensors, &placement(4), &[3.0, 1.0], 20),
            Some(vec![330, 90])
        );
    }

    #[test]
    fn split_refuses_unknown_or_overflowing_capacity() {
        let tensors = [tensor("output.weight", u64::MAX)];
        assert!(project_split_demand(&tensors, &placement(4), &[1.0, 1.0], 20).is_none());
        for shares in [&[][..], &[0.0, 1.0], &[f32::NAN], &[f32::MAX, f32::MAX]] {
            assert!(project_split_demand(&[], &placement(4), shares, 20).is_none());
        }
        assert!(project_split_demand(&[], &placement(4), &[1.0], usize::MAX).is_none());
    }

    #[test]
    fn tied_output_is_charged_to_output_device() {
        let tensors = [
            tensor("token_embd.weight", 50),
            tensor("blk.0.attn_q.weight", 100),
        ];
        assert_eq!(
            project_split_demand(&tensors, &placement(4), &[1.0, 1.0], 20),
            Some(vec![120, 70])
        );
    }
}

#[cfg(test)]
#[test]
fn split_can_fit_when_full_weights_per_device_cannot() {
    use crate::engine::gpu_admission::admit_gpu_working_set;
    const GIB: usize = 1024 * 1024 * 1024;
    let tensors = [
        TensorExtent {
            name: "blk.0.attn_q.weight".into(),
            bytes: 3 * GIB as u64,
        },
        TensorExtent {
            name: "blk.1.attn_q.weight".into(),
            bytes: 3 * GIB as u64,
        },
        TensorExtent {
            name: "blk.2.attn_q.weight".into(),
            bytes: 3 * GIB as u64,
        },
        TensorExtent {
            name: "output.weight".into(),
            bytes: 3 * GIB as u64,
        },
    ];
    let p = Placement {
        n_layer: 3,
        n_gpu_layers: 4,
        moe_experts: MoeExpertPlacement::Gpu,
    };
    let memory = [(8 * GIB, 10 * GIB), (8 * GIB, 10 * GIB)];
    let demands = project_split_demand(&tensors, &p, &[1.0, 1.0], GIB).unwrap();
    assert_eq!(demands, vec![7 * GIB, 7 * GIB]);
    assert!(admit_gpu_working_set(13 * GIB, &memory).is_err());
    for (demand, reading) in demands.iter().zip(memory) {
        assert!(admit_gpu_working_set(*demand, &[reading]).is_ok());
    }
    assert!(admit_gpu_working_set(demands[1], &[(7 * GIB, 10 * GIB)]).is_err());
}
