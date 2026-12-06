use anyhow::Result;
use rayon::prelude::*;
use rustc_hash::{FxBuildHasher, FxHashMap};

use super::index::{FingerprintIndex, MethodEntry};
use super::stability::{instruction_stability, minification_score};
use super::tokens::{InstructionToken, feature_to_token};
use crate::access_flags::DexAccessFlag;
use crate::types::MethodSignatureDto;

#[derive(Debug, Clone)]
pub struct MethodMapCandidate {
    pub method_id: String,
    pub similarity: f64,
}

struct SourceProfile<'a> {
    tokens: Vec<(InstructionToken, f64)>,
    /// Deduplicated `(token, total_weight_in_source, unit_weight)` entries.
    token_bag: Vec<(InstructionToken, f64, f64)>,
    total_weight: f64,
    class_is_readable: bool,
    name: &'a str,
    name_is_readable: bool,
    relevant_access_mask: i32,
    relevant_access_bits: f64,
}

pub fn map_methods(
    source_index: &FingerprintIndex,
    source_method_id: &str,
    target_index: &FingerprintIndex,
    limit: usize,
) -> Result<Vec<MethodMapCandidate>> {
    let (_, source) = source_index
        .method_by_id(source_method_id)
        .ok_or_else(|| anyhow::anyhow!("Method not found in index: {source_method_id}"))?;
    if limit == 0 {
        return Ok(Vec::new());
    }

    let source_profile = build_source_profile(source);
    let source_feature_count = source.instructions.len();

    let mut candidates: Vec<(f64, usize, usize)> = target_index
        .methods
        .par_iter()
        .enumerate()
        .map(|(target_idx, target)| {
            let similarity = method_similarity(source, &source_profile, target) * 100.0;
            let feature_count_delta = source_feature_count.abs_diff(target.instructions.len());
            (similarity, feature_count_delta, target_idx)
        })
        .collect();

    let cmp = |a: &(f64, usize, usize), b: &(f64, usize, usize)| {
        b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then_with(|| {
            target_index.methods[a.2]
                .method_id
                .cmp(&target_index.methods[b.2].method_id)
        })
    };

    if limit < candidates.len() {
        candidates.select_nth_unstable_by(limit, cmp);
        candidates.truncate(limit);
    }
    candidates.sort_by(cmp);

    Ok(candidates
        .into_iter()
        .map(|(similarity, _, target_idx)| MethodMapCandidate {
            method_id: target_index.methods[target_idx].method_id.clone(),
            similarity,
        })
        .collect())
}

fn method_similarity(
    source: &MethodEntry,
    source_profile: &SourceProfile<'_>,
    target: &MethodEntry,
) -> f64 {
    let (instruction_overlap, ordered_coverage) = instruction_similarity(source_profile, target);
    let signature = signature_similarity(
        &source.signature,
        &target.signature,
        source_profile.relevant_access_mask,
        source_profile.relevant_access_bits,
    );
    let identity = identity_similarity(source, source_profile, target);

    (instruction_overlap * 0.45)
        + (ordered_coverage * 0.20)
        + (signature * 0.20)
        + (identity * 0.15)
}

fn build_source_profile(method: &MethodEntry) -> SourceProfile<'_> {
    let tokens: Vec<(InstructionToken, f64)> = method
        .instructions
        .iter()
        .map(|instruction| {
            (
                feature_to_token(instruction),
                instruction_weight(instruction_stability(instruction)),
            )
        })
        .collect();

    let mut bag_map: FxHashMap<InstructionToken, (f64, f64)> =
        FxHashMap::with_capacity_and_hasher(tokens.len(), FxBuildHasher);
    let mut total_weight = 0.0;
    for (token, weight) in &tokens {
        total_weight += *weight;
        if let Some((sum, _)) = bag_map.get_mut(token) {
            *sum += *weight;
        } else {
            bag_map.insert(token.clone(), (*weight, *weight));
        }
    }

    let token_bag = bag_map
        .into_iter()
        .map(|(token, (sum, unit))| (token, sum, unit))
        .collect();

    let name = method_name(&method.method_id);
    let relevant_access_mask = DexAccessFlag::mask_for(DexAccessFlag::MAP_SIMILARITY_RELEVANT);
    let relevant_access_bits = f64::from(relevant_access_mask.count_ones());

    SourceProfile {
        tokens,
        token_bag,
        total_weight,
        class_is_readable: minification_score(&method.class_type) == 0,
        name,
        name_is_readable: minification_score(name) == 0,
        relevant_access_mask,
        relevant_access_bits,
    }
}

fn instruction_weight(stability: i32) -> f64 {
    match stability {
        ..=-2 => 8.0,
        -1 => 6.0,
        0 => 3.0,
        1 => 2.0,
        _ => 1.0,
    }
}

fn instruction_similarity(source: &SourceProfile<'_>, target: &MethodEntry) -> (f64, f64) {
    if source.tokens.is_empty() {
        return if target.instructions.is_empty() {
            (1.0, 1.0)
        } else {
            (0.0, 0.0)
        };
    }
    if target.instructions.is_empty() {
        return (0.0, 0.0);
    }

    let mut intersection = 0.0;
    for (token, source_weight, unit_weight) in &source.token_bag {
        if let Some(positions) = target.instruction_token_positions.get(token) {
            let target_weight = usize_to_f64(positions.len()) * *unit_weight;
            intersection += source_weight.min(target_weight);
        }
    }

    // No shared tokens: both weighted Jaccard and ordered coverage are 0, so we
    // avoid scanning target instructions or computing target total weight.
    if intersection == 0.0 {
        return (0.0, 0.0);
    }

    let target_total_weight: f64 = target
        .instructions
        .iter()
        .map(|instruction| instruction_weight(instruction_stability(instruction)))
        .sum();
    let union = source.total_weight + target_total_weight - intersection;
    let overlap = if union == 0.0 {
        0.0
    } else {
        intersection / union
    };

    let coverage = ordered_coverage(source, target);
    (overlap, coverage)
}

fn ordered_coverage(source: &SourceProfile<'_>, target: &MethodEntry) -> f64 {
    if source.total_weight == 0.0 {
        return 0.0;
    }

    let mut next_target_index = 0_u32;
    let mut matched_weight = 0.0;

    for (source_token, source_weight) in &source.tokens {
        let Some(positions) = target.instruction_token_positions.get(source_token) else {
            continue;
        };
        let idx = positions.partition_point(|&pos| pos < next_target_index);
        let Some(&found_index) = positions.get(idx) else {
            continue;
        };
        matched_weight += *source_weight;
        next_target_index = found_index.saturating_add(1);
    }

    matched_weight / source.total_weight
}

fn signature_similarity(
    source: &MethodSignatureDto,
    target: &MethodSignatureDto,
    relevant_flags: i32,
    total_bits: f64,
) -> f64 {
    let return_score = type_similarity(&source.return_type, &target.return_type);
    let parameter_score = parameter_similarity(&source.parameters, &target.parameters);
    let access_score = access_similarity(
        source.access_flags,
        target.access_flags,
        relevant_flags,
        total_bits,
    );

    (return_score * 0.40) + (parameter_score * 0.45) + (access_score * 0.15)
}

fn parameter_similarity(source: &[String], target: &[String]) -> f64 {
    if source == target {
        return 1.0;
    }
    if source.is_empty() || target.is_empty() {
        return if source.len() == target.len() {
            1.0
        } else {
            0.0
        };
    }

    let aligned = source
        .iter()
        .zip(target.iter())
        .map(|(source, target)| type_similarity(source, target))
        .sum::<f64>();
    let max_len = usize_to_f64(source.len().max(target.len()));

    (aligned / max_len) * 0.75
        + if source.len() == target.len() {
            0.25
        } else {
            0.0
        }
}

fn access_similarity(source: i32, target: i32, relevant_flags: i32, total_bits: f64) -> f64 {
    let source = source & relevant_flags;
    let target = target & relevant_flags;
    if source == target {
        return 1.0;
    }

    let differing_bits = f64::from((source ^ target).count_ones());
    1.0 - (differing_bits / total_bits)
}

fn usize_to_f64(value: usize) -> f64 {
    f64::from(u32::try_from(value).expect("count fits in u32"))
}

fn type_similarity(source: &str, target: &str) -> f64 {
    if source == target {
        return 1.0;
    }

    let source_kind = descriptor_kind(source);
    let target_kind = descriptor_kind(target);
    if source_kind == target_kind {
        0.35
    } else {
        0.0
    }
}

#[derive(PartialEq, Eq)]
enum DescriptorKind<'a> {
    Object,
    Primitive(&'a str),
}

fn identity_similarity(
    source: &MethodEntry,
    source_profile: &SourceProfile<'_>,
    target: &MethodEntry,
) -> f64 {
    let class_score = class_similarity(source, source_profile.class_is_readable, target);
    let member_score = member_similarity(
        source_profile.name,
        source_profile.name_is_readable,
        &target.method_id,
    );

    (class_score * 0.70) + (member_score * 0.30)
}

fn class_similarity(source: &MethodEntry, source_is_readable: bool, target: &MethodEntry) -> f64 {
    if source.class_type == target.class_type {
        return 1.0;
    }

    if source_is_readable && minification_score(&target.class_type) == 0 {
        strsim::jaro_winkler(&source.class_type, &target.class_type).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn member_similarity(source_name: &str, source_is_readable: bool, target_method_id: &str) -> f64 {
    let target_name = method_name(target_method_id);

    if source_name == target_name {
        return 1.0;
    }

    if source_is_readable && minification_score(target_name) == 0 {
        strsim::jaro_winkler(source_name, target_name).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn method_name(method_id: &str) -> &str {
    method_id
        .split_once("->")
        .map_or(method_id, |(_, name_and_signature)| {
            name_and_signature
                .split_once('(')
                .map_or(name_and_signature, |(name, _)| name)
        })
}

fn descriptor_kind(descriptor: &str) -> DescriptorKind<'_> {
    let normalized = descriptor.trim_start_matches('[');
    if normalized.starts_with('L') {
        DescriptorKind::Object
    } else {
        DescriptorKind::Primitive(normalized)
    }
}
