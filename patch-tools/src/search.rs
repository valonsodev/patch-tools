use crate::types::{ApkIdentity, MethodInfoDto};
use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32String};
use rayon::prelude::*;
use std::cmp::Reverse;
use std::collections::HashMap;

fn build_search_haystack(info: &MethodInfoDto) -> String {
    let mut text = String::with_capacity(256);

    text.push_str(&info.defining_class);
    text.push(' ');
    text.push_str(&info.class_name);
    text.push(' ');
    text.push_str(&info.name);
    text.push(' ');
    text.push_str(&info.unique_id);
    text.push(' ');
    text.push_str(&info.short_id);
    text.push(' ');
    text.push_str(&info.java_signature);
    text.push(' ');
    text.push_str(&info.return_type);
    text.push(' ');
    text.push_str(&info.java_return_type);
    text.push(' ');

    for p in &info.parameters {
        text.push_str(p);
        text.push(' ');
    }
    for p in &info.java_parameter_types {
        text.push_str(p);
        text.push(' ');
    }
    for f in &info.java_access_flags {
        text.push_str(f);
        text.push(' ');
    }

    text
}

pub fn build_search_index(methods: &[MethodInfoDto]) -> Vec<Utf32String> {
    methods
        .par_iter()
        .map(|method| Utf32String::from(build_search_haystack(method)))
        .collect()
}

/// Fuzzy-match `query` against each APK's haystacks; query words score
/// independently and sum. Returns `package/version → (total matches, top-`limit` methods)`.
pub fn search_all_apks<'a>(
    apks: impl Iterator<Item = (&'a ApkIdentity, &'a [MethodInfoDto], &'a [Utf32String])>,
    query: &str,
    limit: usize,
) -> HashMap<String, (usize, Vec<MethodInfoDto>)> {
    let pattern = Pattern::new(
        query,
        CaseMatching::Ignore,
        Normalization::Smart,
        AtomKind::Fuzzy,
    );

    let mut results: HashMap<String, (usize, Vec<MethodInfoDto>)> = HashMap::new();

    for (identity, methods, haystacks) in apks {
        debug_assert_eq!(methods.len(), haystacks.len());

        // Rank by index first, then clone only the survivors — a broad query can
        // match thousands of methods that are discarded by the `limit` truncation.
        let mut scored: Vec<(u32, usize)> = haystacks
            .par_iter()
            .enumerate()
            .map_init(
                || Matcher::new(Config::DEFAULT.match_paths()),
                |matcher, (index, haystack)| {
                    pattern
                        .score(haystack.slice(..), matcher)
                        .map(|score| (score, index))
                },
            )
            .flatten()
            .collect();

        let total = scored.len();
        if limit == 0 {
            scored.clear();
        } else {
            if limit < scored.len() {
                scored.select_nth_unstable_by_key(limit, |&(score, idx)| (Reverse(score), idx));
                scored.truncate(limit);
            }
            scored.sort_unstable_by_key(|&(score, idx)| (Reverse(score), idx));
        }

        if !scored.is_empty() {
            let infos: Vec<MethodInfoDto> = scored
                .into_iter()
                .map(|(_, index)| methods[index].clone())
                .collect();
            results.insert(
                format!("{} / {}", identity.package_name, identity.package_version),
                (total, infos),
            );
        }
    }

    results
}
