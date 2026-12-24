use super::*;

fn device(index: usize, registry: &str, kind: LlamaBackendDeviceType) -> LlamaBackendDevice {
    LlamaBackendDevice {
        index,
        name: format!("device{index}"),
        description: String::new(),
        backend: registry.into(),
        memory_total: 1024,
        memory_free: 512,
        device_type: kind,
    }
}

#[test]
fn only_compiled_local_registries_are_selected() {
    use LlamaBackendDeviceType::{Cpu, Gpu, IntegratedGpu};
    let devices = vec![
        device(0, "CPU", Cpu),
        device(1, "RPC", Gpu),
        device(2, "CUDA", Gpu),
        device(3, "MTL", Gpu),
        device(6, "Metal", Gpu),
        device(7, "CUDA", IntegratedGpu),
        device(4, "Vulkan", Gpu),
        device(5, "CUDA", Cpu),
    ];
    for (cuda, metal, expected) in [
        // "Metal" (index 6) is not the ggml registry name and must not match.
        (true, false, vec![2, 7]),
        (false, true, vec![3]),
        (true, true, vec![2, 3, 7]),
    ] {
        let actual: Vec<_> = local_devices(devices.clone(), cuda, metal)
            .unwrap()
            .iter()
            .map(|d| d.index)
            .collect();
        assert_eq!(actual, expected);
    }
    assert!(local_devices(devices, false, false).is_err());
}

#[test]
fn cpu_expert_placement_carries_exactly_the_upstream_override() {
    let pattern = MOE_EXPERT_TENSOR_PATTERN.to_string_lossy().into_owned();
    let cpu = apply_moe_placement(LlamaModelParams::default(), MoeExpertPlacement::Cpu);
    assert_eq!(cpu.tensor_buft_override_patterns(), vec![pattern.clone()]);
    // Moving the params (as the no_alloc probe does) keeps the override.
    let moved = cpu.with_no_alloc(true);
    assert_eq!(moved.tensor_buft_override_patterns(), vec![pattern]);
    let split = apply_moe_placement(
        LlamaModelParams::default(),
        MoeExpertPlacement::CpuBlocks(27),
    );
    let expected = cpu_blocks_pattern(27).to_string_lossy().into_owned();
    let split = split.with_no_alloc(true);
    assert_eq!(split.tensor_buft_override_patterns(), vec![expected]);
    let gpu = apply_moe_placement(LlamaModelParams::default(), MoeExpertPlacement::Gpu);
    assert!(gpu.tensor_buft_override_patterns().is_empty());
}

#[test]
fn missing_or_ambiguous_devices_refuse() {
    use LlamaBackendDeviceType::Gpu;
    assert!(local_devices(vec![], true, false).is_err());
    assert!(local_devices(vec![device(1, "RPC", Gpu)], true, false).is_err());
    assert!(local_devices(
        vec![device(1, "CUDA", Gpu), device(1, "CUDA", Gpu)],
        true,
        false
    )
    .is_err());
}

#[test]
fn binding_requires_stable_order_identity_and_total_but_resamples_free() {
    use LlamaBackendDeviceType::Gpu;
    let mut first = device(2, "CUDA", Gpu);
    first.memory_total = 8 * 1024 * 1024 * 1024;
    first.memory_free = 6 * 1024 * 1024 * 1024;
    let mut second = first.clone();
    second.index = 5;
    second.name = "device5".into();
    let binding = DeviceBinding::from_devices(vec![first.clone(), second.clone()]).unwrap();
    assert_eq!(binding.shares.len(), 2);
    let mut changed = second.clone();
    changed.memory_free -= 1024;
    assert!(binding.sample(vec![first.clone(), changed]).is_ok());
    assert!(binding.sample(vec![second.clone(), first.clone()]).is_err());
    assert!(binding.sample(vec![first.clone()]).is_err());
    let mut changed = second.clone();
    changed.name = "replacement".into();
    assert!(binding.sample(vec![first.clone(), changed]).is_err());
    second.memory_total -= 1024;
    assert!(binding.sample(vec![first, second]).is_err());
}

#[test]
fn invalid_or_exhausted_capacity_cannot_become_split_share() {
    use LlamaBackendDeviceType::Gpu;
    let mut d = device(2, "CUDA", Gpu);
    d.memory_total = 1024 * 1024 * 1024;
    d.memory_free = 0;
    assert!(DeviceBinding::from_devices(vec![d.clone()]).is_err());
    d.memory_free = d.memory_total + 1;
    assert!(DeviceBinding::from_devices(vec![d]).is_err());
}

#[test]
fn single_device_memory_is_raw_and_unknown_for_zero_or_several() {
    use LlamaBackendDeviceType::{Cpu, Gpu};
    let mut one = device(2, "CUDA", Gpu);
    one.memory_free = 0; // exhausted is still a reading
    let cpu = device(0, "CPU", Cpu);
    assert_eq!(
        single_of(vec![cpu.clone(), one.clone()], true, false).unwrap(),
        Some((0, 1024))
    );
    assert_eq!(single_of(vec![cpu.clone()], true, false).unwrap(), None);
    assert_eq!(single_of(vec![one.clone()], false, false).unwrap(), None);
    let two = vec![one.clone(), device(3, "CUDA", Gpu)];
    assert_eq!(single_of(two, true, false).unwrap(), None);
    assert!(single_of(vec![one.clone(), one], true, false).is_err());
}
