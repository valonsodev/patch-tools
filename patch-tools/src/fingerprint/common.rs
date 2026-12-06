use crate::morphe_render::to_morphe_code_string;
use crate::types::{InstructionFeature, MethodFingerprintDto};
use anyhow::{Result, bail};

use super::candidates::{SemanticFingerprint, SignatureCombo};
use super::driver::{FingerprintSearch, MAX_EMITTED_FINGERPRINTS, SearchStrategy};
use super::index::{FingerprintIndex, MethodEntry};
use super::stability::sort_fingerprints;
use super::tokens::{InstructionToken, feature_to_token};
use super::uniqueness::is_unique;
use super::variants::expand_variants;

struct CommonSearchTarget<'a> {
    index: &'a FingerprintIndex,
    target_idx: usize,
    source: &'a MethodEntry,
}

pub fn generate_common<'a>(
    targets: impl IntoIterator<Item = (&'a FingerprintIndex, &'a str)>,
    limit: usize,
) -> Result<Vec<MethodFingerprintDto>> {
    let mut resolved = Vec::new();
    for (index, method_id) in targets {
        let Some((target_idx, source)) = index.method_by_id(method_id) else {
            bail!("Method not found in index: {method_id}");
        };
        resolved.push(CommonSearchTarget {
            index,
            target_idx,
            source,
        });
    }

    if resolved.len() < 2 {
        bail!("common-fingerprint requires at least 2 APK/method pairs");
    }

    let sig_combos = common_signature_combinations(&resolved);
    let sorted_instructions = common_instruction_bases(&resolved);
    let search = FingerprintSearch::new(
        CommonTargets { targets: resolved },
        sig_combos,
        sorted_instructions,
    );

    let mut results = search.run();
    if results.is_empty() {
        bail!(
            "Could not find a common fingerprint that uniquely identifies the selected method in every APK."
        );
    }

    sort_fingerprints(&mut results);
    results.truncate(limit.min(MAX_EMITTED_FINGERPRINTS));

    for fp in &mut results {
        fp.morphe_code = to_morphe_code_string(fp);
    }

    Ok(results)
}

/// Distinguishes the selected method from every other method in each target
/// APK simultaneously, keeping only instruction variants shared by all targets.
struct CommonTargets<'a> {
    targets: Vec<CommonSearchTarget<'a>>,
}

impl SearchStrategy for CommonTargets<'_> {
    fn variant_accepted(&self, tokens: &[InstructionToken]) -> bool {
        tokens_are_common(&self.targets, tokens)
    }

    fn is_unique(&self, semantic: &SemanticFingerprint) -> bool {
        self.targets
            .iter()
            .all(|target| is_unique(target.index, semantic, target.target_idx, None))
    }
}

fn common_signature_combinations(targets: &[CommonSearchTarget<'_>]) -> Vec<SignatureCombo> {
    let first = &targets[0].source.signature;

    let return_type = targets
        .iter()
        .all(|target| target.source.signature.return_type == first.return_type)
        .then(|| first.return_type.clone());
    let access_flags = targets
        .iter()
        .all(|target| target.source.signature.access_flags == first.access_flags)
        .then_some(first.access_flags);
    let parameters = targets
        .iter()
        .all(|target| target.source.signature.parameters == first.parameters)
        .then(|| first.parameters.clone());

    let mut combos = Vec::new();
    for mask in 0..8_u8 {
        combos.push(SignatureCombo {
            return_type: if mask & 1 != 0 {
                return_type.clone()
            } else {
                None
            },
            access_flags: if mask & 2 != 0 { access_flags } else { None },
            parameters: if mask & 4 != 0 {
                parameters.clone()
            } else {
                None
            },
        });
    }

    combos.sort_by_key(SignatureCombo::size);
    combos.dedup_by(|a, b| {
        a.return_type == b.return_type
            && a.access_flags == b.access_flags
            && a.parameters == b.parameters
    });
    combos
}

fn common_instruction_bases(targets: &[CommonSearchTarget<'_>]) -> Vec<InstructionFeature> {
    let mut scored = targets[0]
        .source
        .instructions
        .iter()
        .enumerate()
        .filter_map(|(position, feature)| {
            common_instruction_score(targets, feature)
                .map(|score| (score, position, feature.clone()))
        })
        .collect::<Vec<_>>();

    scored.sort_by_key(|(score, position, _)| (*score, *position));
    scored.into_iter().map(|(_, _, feature)| feature).collect()
}

fn common_instruction_score(
    targets: &[CommonSearchTarget<'_>],
    feature: &InstructionFeature,
) -> Option<usize> {
    let single = [feature];
    expand_variants(&single)
        .into_iter()
        .filter_map(|variant| {
            let tokens: Vec<InstructionToken> = variant.iter().map(feature_to_token).collect();
            tokens_are_common(targets, &tokens).then(|| {
                tokens.iter().fold(0usize, |acc, token| {
                    targets.iter().fold(acc, |acc, target| {
                        let count = target
                            .index
                            .instruction_token_posting
                            .get(token)
                            .map_or(usize::MAX / 4, Vec::len);
                        acc.saturating_add(count)
                    })
                })
            })
        })
        .min()
}

fn tokens_are_common(targets: &[CommonSearchTarget<'_>], tokens: &[InstructionToken]) -> bool {
    targets.iter().all(|target| {
        tokens.iter().all(|token| {
            target
                .source
                .instruction_token_positions
                .contains_key(token)
        })
    })
}
