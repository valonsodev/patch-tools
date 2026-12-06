use anyhow::Result;

use super::candidates::SemanticFingerprint;
use super::index::FingerprintIndex;
use super::tokens::is_subsequence;

pub(crate) fn class_scope_for_method<'a>(
    index: &'a FingerprintIndex,
    target_method_id: &str,
) -> Result<&'a [u32]> {
    let class_type = index
        .method_by_id(target_method_id)
        .map(|(_, method)| method.class_type.as_str())
        .ok_or_else(|| anyhow::anyhow!("Method not found in index: {target_method_id}"))?;
    let scope = index
        .class_method_indices
        .get(class_type)
        .ok_or_else(|| anyhow::anyhow!("Class not found in index: {class_type}"))?;
    Ok(scope.as_slice())
}

pub(crate) fn is_unique(
    index: &FingerprintIndex,
    fingerprint: &SemanticFingerprint,
    target_idx: usize,
    scope: Option<&[u32]>,
) -> bool {
    let target_idx_u32 = u32::try_from(target_idx).expect("target index exceeds u32 range");
    let instr_tokens = &fingerprint.instructions;

    let mut stack_lists: [&[u32]; 16] = [&[]; 16];
    let mut stack_len = 0usize;
    let mut heap_lists: Vec<&[u32]> = Vec::new();
    let mut use_heap = false;

    macro_rules! push_list {
        ($slice:expr) => {{
            let slice: &[u32] = $slice;
            if use_heap {
                heap_lists.push(slice);
            } else if stack_len < stack_lists.len() {
                stack_lists[stack_len] = slice;
                stack_len += 1;
            } else {
                heap_lists = Vec::with_capacity(stack_lists.len() + 4);
                heap_lists.extend_from_slice(&stack_lists);
                heap_lists.push(slice);
                use_heap = true;
            }
        }};
    }

    if let Some(ref return_type) = fingerprint.return_type {
        let Some(posting) = index.return_type_posting.get(return_type.as_str()) else {
            return false;
        };
        push_list!(posting.as_slice());
    }
    if let Some(access_flags) = fingerprint.access_flags {
        let Some(posting) = index.access_flags_posting.get(&access_flags) else {
            return false;
        };
        push_list!(posting.as_slice());
    }
    if let Some(ref parameters) = fingerprint.parameters {
        let Some(posting) = index.parameters_posting.get(parameters.as_slice()) else {
            return false;
        };
        push_list!(posting.as_slice());
    }
    for token in instr_tokens {
        let Some(posting) = index.instruction_token_posting.get(token) else {
            return false;
        };
        push_list!(posting.as_slice());
    }

    if !use_heap && stack_len == 0 {
        return false;
    }

    if let Some(scope_indices) = scope {
        push_list!(scope_indices);
    }

    let lists = sort_and_dedup_lists(if use_heap {
        heap_lists.as_mut_slice()
    } else {
        &mut stack_lists[..stack_len]
    });

    if lists[0].is_empty() || lists[0].binary_search(&target_idx_u32).is_err() {
        return false;
    }

    let needs_subsequence = instr_tokens.len() > 1;
    if lists.len() == 1 && !needs_subsequence {
        return lists[0].len() == 1 && lists[0][0] == target_idx_u32;
    }

    matches_only_target(
        index,
        lists,
        instr_tokens,
        needs_subsequence,
        target_idx_u32,
    )
}

fn sort_and_dedup_lists<'a, 'b>(lists: &'b mut [&'a [u32]]) -> &'b [&'a [u32]] {
    lists.sort_unstable_by_key(|posting| (posting.len(), posting.as_ptr() as usize));
    let mut unique_len = 0usize;
    for i in 0..lists.len() {
        if unique_len == 0 || !std::ptr::eq(lists[unique_len - 1], lists[i]) {
            lists[unique_len] = lists[i];
            unique_len += 1;
        }
    }
    &lists[..unique_len]
}

fn matches_only_target(
    index: &FingerprintIndex,
    lists: &[&[u32]],
    instr_tokens: &[super::tokens::InstructionToken],
    needs_subsequence: bool,
    target_idx_u32: u32,
) -> bool {
    let k = lists.len();
    let mut stack_cursors = [0usize; 16];
    let mut heap_cursors;
    let cursors: &mut [usize] = if k <= stack_cursors.len() {
        &mut stack_cursors[..k]
    } else {
        heap_cursors = vec![0usize; k];
        &mut heap_cursors
    };

    let mut matched_target = false;
    let mut i0 = 0usize;
    let first_list = lists[0];

    'outer: while i0 < first_list.len() {
        let candidate = first_list[i0];
        let mut list_idx = 1;
        while list_idx < k {
            let list = lists[list_idx];
            let pos = gallop_lower_bound(list, cursors[list_idx], candidate);
            cursors[list_idx] = pos;
            let Some(&val) = list.get(pos) else {
                break 'outer;
            };
            if val == candidate {
                list_idx += 1;
            } else {
                i0 = gallop_lower_bound(first_list, i0 + 1, val);
                continue 'outer;
            }
        }

        i0 += 1;
        for cursor in &mut cursors[1..k] {
            *cursor += 1;
        }

        let method_idx_usize =
            usize::try_from(candidate).expect("method index exceeds usize range");
        if needs_subsequence
            && !is_subsequence(
                instr_tokens,
                &index.methods[method_idx_usize].instruction_token_positions,
            )
        {
            continue;
        }

        if candidate == target_idx_u32 {
            matched_target = true;
        } else {
            return false;
        }
    }

    matched_target
}

#[inline]
fn gallop_lower_bound(slice: &[u32], start: usize, target: u32) -> usize {
    let len = slice.len();
    if start >= len || slice[start] >= target {
        return start;
    }
    let mut lo = start;
    let mut step = 1usize;
    while let Some(&val) = slice.get(lo.saturating_add(step)) {
        if val < target {
            lo += step;
            step <<= 1;
        } else {
            break;
        }
    }
    let hi = lo.saturating_add(step).min(len);
    lo + 1 + slice[lo + 1..hi].partition_point(|&x| x < target)
}
