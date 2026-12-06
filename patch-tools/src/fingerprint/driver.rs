//! The shared fingerprint search engine. Both the single-method search
//! (`generate`) and the cross-APK common search (`common`) walk candidate
//! fingerprints in ascending size order, deduplicate them, and keep the ones a
//! [`SearchStrategy`] deems uniquely identifying. Only the strategy differs.

use crate::types::{InstructionFeature, MethodFingerprintDto};
use itertools::{Either, Itertools};
use rayon::prelude::*;
use rustc_hash::FxHashSet;

use super::candidates::{
    Candidate, SemanticFingerprint, SignatureCombo, build_fingerprint, to_semantic,
};
use super::tokens::{InstructionToken, feature_to_token};
use super::variants::expand_variants;

pub(super) const MAX_EMITTED_FINGERPRINTS: usize = 5000;
const FINGERPRINT_BATCH_SIZE: usize = 4096;

/// The parts of a fingerprint search that differ between the single-method and
/// common (cross-APK) variants. Must be `Sync`: uniqueness is checked in
/// parallel with rayon.
pub(super) trait SearchStrategy: Sync {
    /// Whether an expanded instruction variant's tokens are eligible for this
    /// search. The single-method search accepts everything; the common search
    /// keeps only variants present in every target.
    fn variant_accepted(&self, tokens: &[InstructionToken]) -> bool;

    /// Whether `semantic` uniquely identifies the search target(s).
    fn is_unique(&self, semantic: &SemanticFingerprint) -> bool;
}

pub(super) struct FingerprintSearch<S: SearchStrategy> {
    strategy: S,
    sig_combos: Vec<SignatureCombo>,
    sorted_instructions: Vec<InstructionFeature>,
    state: SearchState,
}

struct SearchState {
    seen: FxHashSet<SemanticFingerprint>,
    results: Vec<MethodFingerprintDto>,
    batch: Vec<Candidate>,
}

impl<S: SearchStrategy> FingerprintSearch<S> {
    pub(super) fn new(
        strategy: S,
        sig_combos: Vec<SignatureCombo>,
        sorted_instructions: Vec<InstructionFeature>,
    ) -> Self {
        Self {
            strategy,
            sig_combos,
            sorted_instructions,
            state: SearchState {
                seen: FxHashSet::default(),
                results: Vec::new(),
                batch: Vec::with_capacity(FINGERPRINT_BATCH_SIZE),
            },
        }
    }

    /// Search fingerprints in ascending size order until every size is exhausted
    /// or the emission cap is hit, then return the collected fingerprints.
    pub(super) fn run(mut self) -> Vec<MethodFingerprintDto> {
        let max_total = self.max_total_size();
        for total_size in 1..=max_total {
            if self.collect_total_size(total_size) {
                break;
            }
        }
        self.state.flush_batch(&self.strategy, &self.sig_combos);
        self.state.results
    }

    fn max_total_size(&self) -> usize {
        let max_general = self
            .sig_combos
            .iter()
            .map(SignatureCombo::size)
            .max()
            .unwrap_or(0);
        max_general + self.sorted_instructions.len()
    }

    fn collect_total_size(&mut self, total_size: usize) -> bool {
        for (combo_idx, sig_combo) in self.sig_combos.iter().enumerate() {
            let Some(instr_size) = total_size.checked_sub(sig_combo.size()) else {
                continue;
            };
            if instr_size > self.sorted_instructions.len() {
                continue;
            }

            if self.state.collect_instruction_size(
                &self.strategy,
                &self.sig_combos,
                &self.sorted_instructions,
                total_size,
                combo_idx,
                sig_combo,
                instr_size,
            ) {
                return true;
            }
        }

        self.state.flush_batch(&self.strategy, &self.sig_combos);
        self.state.results.len() >= MAX_EMITTED_FINGERPRINTS
    }
}

impl SearchState {
    #[allow(clippy::too_many_arguments)]
    fn collect_instruction_size<S: SearchStrategy>(
        &mut self,
        strategy: &S,
        sig_combos: &[SignatureCombo],
        sorted_instructions: &[InstructionFeature],
        total_size: usize,
        combo_idx: usize,
        sig_combo: &SignatureCombo,
        instr_size: usize,
    ) -> bool {
        let effective_rt = sig_combo.effective_return_type();
        let instr_combos = if instr_size == 0 {
            Either::Left(std::iter::once(Vec::new()))
        } else {
            Either::Right(sorted_instructions.iter().combinations(instr_size))
        };

        for mut instr_combo in instr_combos {
            instr_combo.sort_by_key(|f| f.index);
            if self.collect_variants(
                strategy,
                sig_combos,
                total_size,
                combo_idx,
                sig_combo,
                effective_rt,
                &instr_combo,
            ) {
                return true;
            }
        }

        false
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_variants<S: SearchStrategy>(
        &mut self,
        strategy: &S,
        sig_combos: &[SignatureCombo],
        total_size: usize,
        combo_idx: usize,
        sig_combo: &SignatureCombo,
        effective_rt: Option<&str>,
        instr_combo: &[&InstructionFeature],
    ) -> bool {
        for variant in expand_variants(instr_combo) {
            let tokens: Vec<InstructionToken> = variant.iter().map(feature_to_token).collect();
            if !strategy.variant_accepted(&tokens) {
                continue;
            }

            let semantic = to_semantic(
                effective_rt,
                sig_combo.access_flags,
                sig_combo.parameters.as_deref(),
                tokens,
            );

            if self.seen.contains(&semantic) {
                continue;
            }
            self.seen.insert(semantic.clone());

            self.batch.push(Candidate {
                semantic,
                combo_idx,
                variant,
            });

            if self.batch.len() >= FINGERPRINT_BATCH_SIZE {
                self.flush_batch(strategy, sig_combos);
                if total_size > 1 && self.results.len() >= MAX_EMITTED_FINGERPRINTS {
                    return true;
                }
            }
        }

        false
    }

    fn flush_batch<S: SearchStrategy>(&mut self, strategy: &S, sig_combos: &[SignatureCombo]) {
        if self.batch.is_empty() {
            return;
        }

        let candidates = std::mem::take(&mut self.batch);
        let unique: Vec<Candidate> = candidates
            .into_par_iter()
            .filter(|candidate| strategy.is_unique(&candidate.semantic))
            .collect();

        for candidate in unique {
            self.results.push(build_fingerprint(
                &sig_combos[candidate.combo_idx],
                candidate.semantic.return_type,
                candidate.variant,
            ));
        }
    }
}
