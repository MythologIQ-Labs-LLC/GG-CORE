//! llama.cpp override pattern for `MoeExpertPlacement::CpuBlocks`.
//!
//! One digit-range pattern covers blocks `0..n`. llama.cpp compiles every
//! override with `std::regex` for every tensor, so one compact pattern is
//! used instead of one override per block.

use std::collections::BTreeMap;
use std::ffi::{CStr, CString};
use std::sync::{Mutex, OnceLock, PoisonError};

/// Digit-class alternation matching exactly the decimals `0..n` (`n >= 1`).
fn below(n: u32) -> String {
    let last = n.saturating_sub(1).to_string();
    let width = last.len();
    let mut parts: Vec<String> = (1..width)
        .map(|w| match w {
            1 => "[0-9]".to_string(),
            _ => format!("[1-9]{}", "[0-9]".repeat(w - 1)),
        })
        .collect();
    let mut prefix = String::new();
    for (i, digit) in last.bytes().map(|b| b - b'0').enumerate() {
        let rest = width - i - 1;
        let low = u8::from(i == 0 && width > 1);
        // The final digit is inclusive; earlier ones continue in `prefix`.
        let high = if rest == 0 { digit + 1 } else { digit };
        if high > low {
            let tail = "[0-9]".repeat(rest);
            parts.push(format!("{prefix}[{low}-{}]{tail}", high - 1));
        }
        prefix.push(char::from(b'0' + digit));
    }
    parts.join("|")
}

fn pattern(n: u32) -> String {
    format!(
        "^blk\\.({})\\.ffn_(up|down|gate|gate_up)_(ch|)exps",
        below(n)
    )
}

/// The pattern for blocks `0..n`, kept for the life of the process.
///
/// The native parameters store the raw pointer without copying the string.
/// `n` is bounded by `MAX_CPU_BLOCKS`, so the retained set is small.
pub(super) fn cpu_blocks_pattern(n: u32) -> &'static CStr {
    static INTERNED: OnceLock<Mutex<BTreeMap<u32, &'static CStr>>> = OnceLock::new();
    let mut map = INTERNED
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    map.entry(n).or_insert_with(|| {
        let owned = CString::new(pattern(n)).expect("the pattern holds no NUL");
        Box::leak(owned.into_boxed_c_str())
    })
}

#[cfg(test)]
mod tests {
    use super::super::offload_moe_policy::{MoeExpertPlacement, MAX_CPU_BLOCKS};
    use super::*;

    #[test]
    fn ranges_have_the_documented_shape() {
        assert_eq!(below(1), "[0-0]");
        assert_eq!(below(10), "[0-9]");
        assert_eq!(below(27), "[0-9]|[1-1][0-9]|2[0-6]");
    }

    #[test]
    fn every_block_count_matches_exactly_the_lower_blocks() {
        for n in 1..=MAX_CPU_BLOCKS {
            let re = regex::Regex::new(&pattern(n)).expect("valid pattern");
            for block in 0..=1100u32 {
                let name = format!("blk.{block}.ffn_up_exps.weight");
                assert_eq!(re.is_match(&name), block < n, "n {n} block {block}");
            }
        }
    }

    #[test]
    fn the_rust_rule_agrees_with_the_native_pattern() {
        let names = [
            "ffn_up_exps.weight",
            "ffn_down_exps.weight",
            "ffn_gate_exps.weight",
            "ffn_gate_up_exps.weight",
            "ffn_down_chexps.weight",
            "ffn_up_shexp.weight",
            "ffn_gate_inp.weight",
            "ffn_up.weight",
            "attn_v_exps.weight",
        ];
        let blocks = [
            "0", "4", "5", "11", "12", "13", "05", "+5", "-1", "", "x", "120",
        ];
        for n in [1, 5, 12, 40, 121] {
            let re = regex::Regex::new(&pattern(n)).expect("valid pattern");
            let rule = MoeExpertPlacement::CpuBlocks(n);
            for name in names {
                for block in blocks {
                    let full = format!("blk.{block}.{name}");
                    assert_eq!(rule.expert_on_host(&full), re.is_match(&full), "{full}");
                }
                assert!(!rule.expert_on_host(name) && !re.is_match(name));
            }
        }
    }

    #[test]
    fn interning_returns_one_stable_pointer_per_count() {
        let first = cpu_blocks_pattern(7);
        assert_eq!(first.as_ptr(), cpu_blocks_pattern(7).as_ptr());
        assert_ne!(first, cpu_blocks_pattern(8));
        assert_eq!(first.to_str().unwrap(), pattern(7));
    }
}
