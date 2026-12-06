use crate::types::{InstructionFeature, MethodFeaturesDto, MethodInfoDto, MethodSignatureDto};
use rayon::prelude::*;
use rustc_hash::{FxBuildHasher, FxHashMap};

use super::tokens::{InstructionToken, feature_to_index_tokens};

pub(crate) struct MethodEntry {
    pub method_id: String,
    pub class_type: String,
    pub signature: MethodSignatureDto,
    pub instructions: Vec<InstructionFeature>,
    pub instruction_token_positions: FxHashMap<InstructionToken, Vec<u32>>,
}

pub struct FingerprintIndex {
    pub(crate) methods: Vec<MethodEntry>,
    pub(crate) method_index_by_id: FxHashMap<String, usize>,
    pub(crate) class_method_indices: FxHashMap<String, Vec<u32>>,
    pub(crate) return_type_posting: FxHashMap<String, Vec<u32>>,
    pub(crate) access_flags_posting: FxHashMap<i32, Vec<u32>>,
    pub(crate) parameters_posting: FxHashMap<Vec<String>, Vec<u32>>,
    pub(crate) instruction_token_posting: FxHashMap<InstructionToken, Vec<u32>>,
}

impl FingerprintIndex {
    pub fn method_index_by_id(&self, method_id: &str) -> Option<usize> {
        self.method_index_by_id.get(method_id).copied()
    }

    pub fn contains_method_id(&self, method_id: &str) -> bool {
        self.method_index_by_id.contains_key(method_id)
    }

    pub fn class_method_indices(&self) -> impl Iterator<Item = (&str, &[u32])> {
        self.class_method_indices
            .iter()
            .map(|(class_type, indices)| (class_type.as_str(), indices.as_slice()))
    }

    pub(crate) fn method_by_id(&self, method_id: &str) -> Option<(usize, &MethodEntry)> {
        self.method_index_by_id
            .get(method_id)
            .copied()
            .and_then(|index| self.methods.get(index).map(|method| (index, method)))
    }

    pub(crate) fn method(&self, index: usize) -> Option<&MethodEntry> {
        self.methods.get(index)
    }
}

pub fn build_index(
    method_infos: &[MethodInfoDto],
    method_features: Vec<MethodFeaturesDto>,
) -> FingerprintIndex {
    debug_assert_eq!(method_infos.len(), method_features.len());

    let indexed_methods: Vec<MethodEntry> = method_infos
        .par_iter()
        .zip(method_features.into_par_iter())
        .map(|(info, features)| {
            // The proto fields are guaranteed populated by `engine_jni::validate_method_data`.
            let signature = features.signature.expect(
                "validated method features missing signature (must be checked at the JNI boundary)",
            );
            let mut positions_map: FxHashMap<InstructionToken, Vec<u32>> =
                FxHashMap::with_capacity_and_hasher(features.instructions.len(), FxBuildHasher);
            for (instruction_index, feature) in features.instructions.iter().enumerate() {
                let instruction_index =
                    u32::try_from(instruction_index).expect("instruction index exceeds u32 range");
                let (base, extra) = feature_to_index_tokens(feature);
                positions_map
                    .entry(base)
                    .or_default()
                    .push(instruction_index);
                if let Some(token) = extra {
                    positions_map
                        .entry(token)
                        .or_default()
                        .push(instruction_index);
                }
            }

            MethodEntry {
                method_id: info.unique_id.clone(),
                class_type: info.defining_class.clone(),
                signature,
                instructions: features.instructions,
                instruction_token_positions: positions_map,
            }
        })
        .collect();

    let mut method_index_by_id =
        FxHashMap::with_capacity_and_hasher(indexed_methods.len(), FxBuildHasher);
    let mut class_method_indices: FxHashMap<String, Vec<u32>> = FxHashMap::default();
    let mut return_type_posting: FxHashMap<String, Vec<u32>> = FxHashMap::default();
    let mut access_flags_posting: FxHashMap<i32, Vec<u32>> = FxHashMap::default();
    let mut parameters_posting: FxHashMap<Vec<String>, Vec<u32>> = FxHashMap::default();
    let mut instruction_token_posting: FxHashMap<InstructionToken, Vec<u32>> = FxHashMap::default();

    for (idx, method) in indexed_methods.iter().enumerate() {
        let idx_u32 = u32::try_from(idx).expect("method index exceeds u32 range");
        method_index_by_id.insert(method.method_id.clone(), idx);

        if let Some(indices) = class_method_indices.get_mut(&method.class_type) {
            indices.push(idx_u32);
        } else {
            class_method_indices.insert(method.class_type.clone(), vec![idx_u32]);
        }

        if let Some(posting) = return_type_posting.get_mut(&method.signature.return_type) {
            posting.push(idx_u32);
        } else {
            return_type_posting.insert(method.signature.return_type.clone(), vec![idx_u32]);
        }

        access_flags_posting
            .entry(method.signature.access_flags)
            .or_default()
            .push(idx_u32);

        if let Some(posting) = parameters_posting.get_mut(&method.signature.parameters) {
            posting.push(idx_u32);
        } else {
            parameters_posting.insert(method.signature.parameters.clone(), vec![idx_u32]);
        }

        for token in method.instruction_token_positions.keys() {
            if let Some(posting) = instruction_token_posting.get_mut(token) {
                posting.push(idx_u32);
            } else {
                instruction_token_posting.insert(token.clone(), vec![idx_u32]);
            }
        }
    }

    FingerprintIndex {
        methods: indexed_methods,
        method_index_by_id,
        class_method_indices,
        return_type_posting,
        access_flags_posting,
        parameters_posting,
        instruction_token_posting,
    }
}
