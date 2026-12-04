use crate::morphe_render::{to_morphe_code_string, to_morphe_code_string_with_class_fingerprint};
use crate::types::{InstructionFeature, MethodFingerprintDto};
use anyhow::{Result, bail};

use super::candidates::{
    SemanticFingerprint, signature_combinations, sort_instructions_by_selectivity,
};
use super::driver::{FingerprintSearch, MAX_EMITTED_FINGERPRINTS, SearchStrategy};
use super::index::FingerprintIndex;
use super::stability::{compare_fingerprints, sort_fingerprints};
use super::uniqueness::{class_scope_for_method, is_unique};

pub struct ClassFingerprintCandidate {
    pub source_method_id: String,
    pub fingerprint: MethodFingerprintDto,
}

pub fn generate_all(
    index: &FingerprintIndex,
    target_method_id: &str,
    limit: usize,
) -> Result<Vec<MethodFingerprintDto>> {
    generate_all_scoped(index, target_method_id, limit, None)
}

pub fn generate_class_scoped(
    index: &FingerprintIndex,
    target_method_id: &str,
    limit: usize,
) -> Result<Vec<MethodFingerprintDto>> {
    let scope = class_scope_for_method(index, target_method_id)?;
    generate_all_scoped(index, target_method_id, limit, Some(scope))
}

pub fn best_class_fingerprint_for_method(
    index: &FingerprintIndex,
    target_method_id: &str,
) -> Result<ClassFingerprintCandidate> {
    let class_type = index
        .method_by_id(target_method_id)
        .map(|(_, method)| method.class_type.clone())
        .ok_or_else(|| anyhow::anyhow!("Method not found in index: {target_method_id}"))?;
    generate_class_fingerprints(index, &class_type, 1)?
        .into_iter()
        .next()
        .ok_or_else(|| {
            anyhow::anyhow!(
                "Could not distinguish class '{class_type}' from all other classes using any method fingerprint."
            )
        })
}

pub fn apply_class_fingerprint_to_results(
    results: &mut [MethodFingerprintDto],
    class_fingerprint: &MethodFingerprintDto,
) {
    for fp in results {
        fp.size = fp
            .size
            .saturating_add(class_fingerprint.size)
            .saturating_add(1);
        fp.morphe_code = to_morphe_code_string_with_class_fingerprint(fp, class_fingerprint);
    }
}

pub fn generate_class_fingerprints(
    index: &FingerprintIndex,
    class_type: &str,
    limit: usize,
) -> Result<Vec<ClassFingerprintCandidate>> {
    let method_indices = index
        .class_method_indices
        .get(class_type)
        .ok_or_else(|| anyhow::anyhow!("Class not found in index: {class_type}"))?;

    let mut candidates = Vec::new();
    for &method_idx in method_indices {
        let method_idx = usize::try_from(method_idx).expect("method index exceeds usize range");
        let method = index
            .method(method_idx)
            .ok_or_else(|| anyhow::anyhow!("Method missing for class fingerprint candidate"))?;
        let method_id = &method.method_id;

        let Ok(mut fingerprints) = generate_all(index, method_id, 1) else {
            continue;
        };
        let Some(fingerprint) = fingerprints.pop() else {
            continue;
        };
        candidates.push(ClassFingerprintCandidate {
            source_method_id: method_id.clone(),
            fingerprint,
        });
    }

    if candidates.is_empty() {
        bail!(
            "Could not distinguish class '{class_type}' from all other classes using any method fingerprint."
        );
    }

    candidates.sort_by(|a, b| compare_fingerprints(&a.fingerprint, &b.fingerprint));
    candidates.truncate(limit.min(MAX_EMITTED_FINGERPRINTS));
    Ok(candidates)
}

fn generate_all_scoped(
    index: &FingerprintIndex,
    target_method_id: &str,
    limit: usize,
    scope: Option<&[u32]>,
) -> Result<Vec<MethodFingerprintDto>> {
    let (target_idx, source) = index
        .method_by_id(target_method_id)
        .ok_or_else(|| anyhow::anyhow!("Method not found in index: {target_method_id}"))?;

    let search = FingerprintSearch::new(
        SingleTarget {
            index,
            target_idx,
            scope,
        },
        signature_combinations(&source.signature),
        sort_instructions_by_selectivity(index, &source.instructions),
    );
    let mut results = search.run();

    if results.is_empty() {
        let scope_label = match scope {
            Some(_) => "all other methods in its class",
            None => "all other methods",
        };
        bail!("Could not distinguish target method '{target_method_id}' from {scope_label}.");
    }

    sort_fingerprints(&mut results);

    results.truncate(limit.min(MAX_EMITTED_FINGERPRINTS));

    for fp in &mut results {
        fp.morphe_code = to_morphe_code_string(fp);
    }

    Ok(results)
}

/// Distinguishes a single target method from every other method (optionally
/// scoped to its own class).
struct SingleTarget<'a> {
    index: &'a FingerprintIndex,
    target_idx: usize,
    scope: Option<&'a [u32]>,
}

impl SearchStrategy for SingleTarget<'_> {
    fn variant_accepted(&self, _variant: &[InstructionFeature]) -> bool {
        true
    }

    fn is_unique(&self, semantic: &SemanticFingerprint) -> bool {
        is_unique(self.index, semantic, self.target_idx, self.scope)
    }
}
