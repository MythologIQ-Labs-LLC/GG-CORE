//! Physical free memory of the one GPU, counting every program.
//!
//! On Windows, CUDA's free figure can leave out memory other programs hold:
//! on the measured desktop it stayed at 15,037 MiB while NVML reported about
//! 13,300 MiB. NVML (what `nvidia-smi` shows) is read only to word a refusal;
//! no admission verdict uses it.

/// One physical reading. Each platform constructs only some variants.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Physical {
    /// Free bytes, counting every program on the device.
    Free(usize),
    /// This platform has a separate figure, but it could not be read.
    Unreadable,
    /// The backend's own figure is the one to use here.
    NotSeparate,
}

impl Physical {
    /// The lower of the backend's free figure and the physical one.
    pub(crate) fn limit(self, backend_free: usize) -> usize {
        match self {
            Self::Free(bytes) => bytes.min(backend_free),
            Self::Unreadable | Self::NotSeparate => backend_free,
        }
    }
}

/// Read the device whose backend total is `backend_total`.
pub(crate) fn physical_free(backend_total: usize) -> Physical {
    #[cfg(windows)]
    {
        nvml::read()
            .and_then(|(count, free, total)| judge(count, free, total, backend_total))
            .map_or(Physical::Unreadable, Physical::Free)
    }
    #[cfg(not(windows))]
    {
        let _ = backend_total;
        Physical::NotSeparate
    }
}

/// Accept a reading only for the single device it must describe: one device,
/// a consistent pair, and a total within 5% of the backend's.
#[cfg(any(windows, test))]
fn judge(count: u32, free: u64, total: u64, backend_total: usize) -> Option<usize> {
    let backend = u64::try_from(backend_total).ok()?;
    let same_device = count == 1 && backend > 0 && total.abs_diff(backend) <= backend / 20;
    (same_device && free <= total)
        .then(|| usize::try_from(free).ok())
        .flatten()
}

#[cfg(windows)]
#[path = "gpu_physical_nvml.rs"]
mod nvml;

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1024 * 1024;
    const CUDA_TOTAL: usize = 16_276 * 1024 * 1024;

    #[test]
    fn the_measured_desktop_reading_is_accepted() {
        let free = judge(1, 13_407 * MIB, 16_303 * MIB, CUDA_TOTAL);
        assert_eq!(free, Some((13_407 * MIB) as usize));
    }

    #[test]
    fn another_or_ambiguous_device_is_not_accepted() {
        for count in [0, 2] {
            assert_eq!(judge(count, MIB, 16_303 * MIB, CUDA_TOTAL), None);
        }
        assert_eq!(judge(1, MIB, 24_000 * MIB, CUDA_TOTAL), None);
        assert_eq!(judge(1, MIB, 12_000 * MIB, CUDA_TOTAL), None);
        assert_eq!(judge(1, 16_304 * MIB, 16_303 * MIB, CUDA_TOTAL), None);
        assert_eq!(judge(1, 0, 0, 0), None);
    }

    #[test]
    fn the_lower_figure_wins_and_a_missing_one_changes_nothing() {
        assert_eq!(Physical::Free(5).limit(9), 5);
        assert_eq!(Physical::Free(9).limit(5), 5);
        assert_eq!(Physical::Unreadable.limit(9), 9);
        assert_eq!(Physical::NotSeparate.limit(9), 9);
    }

    /// Init and shutdown are paired: repeated reads keep answering alike,
    /// with or without an NVIDIA driver on the host.
    #[test]
    fn repeated_reads_agree_in_kind() {
        let kind = |p: Physical| std::mem::discriminant(&p);
        let first = kind(physical_free(CUDA_TOTAL));
        for _ in 0..5 {
            assert_eq!(kind(physical_free(CUDA_TOTAL)), first);
        }
    }
}
