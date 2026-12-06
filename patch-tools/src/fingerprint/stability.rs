use std::cmp::Reverse;

use crate::types::{InstructionFeature, MethodFingerprintDto, instruction_feature};

/// JVM primitive type descriptors and names — never minified.
const PRIMITIVE_NAMES: &[&str] = &[
    "boolean", "byte", "char", "double", "float", "int", "long", "short", "void", "z", "b", "c",
    "d", "f", "i", "j", "s", "v",
];

/// Well-known package prefixes — not obfuscation.
const KNOWN_PACKAGES: &[&str] = &[
    "android", "androidx", "app", "com", "dalvik", "dev", "io", "java", "javax", "kotlin",
    "kotlinx", "me", "net", "okhttp3", "okio", "org",
];

/// Compiler-generated suffixes / infixes that look short or strange but are
/// stable across versions.  Matched case-insensitively.
const COMPILER_PATTERNS: &[&str] = &[
    "Companion",
    "DefaultImpls",
    "WhenMappings",
    "Intrinsics",
    "Lambda",
    "lambda",
    "Metadata",
    "Delegates",
];

/// Substrings that signal a compiler-generated name when they appear anywhere
/// inside a segment (e.g. `$Lambda$`, `$$1`).  Checked with `contains`.
const COMPILER_INFIXES: &[&str] = &[
    "$Lambda$", "$lambda$", "$$", "$1", "$2", "$3", "$4", "$5", "$6", "$7", "$8", "$9",
];

/// Short 2-letter identifiers that are real words / common abbreviations in
/// Android / JVM code — should *not* be treated as minified.
const KNOWN_SHORT_SEGMENTS: &[&str] = &[
    "io", "db", "ui", "rx", "id", "tv", "os", "gl", "di", "vm", "op", "am", "pm", "wm", "ok", "no",
    "on", "to", "of", "at", "by", "do", "go", "in", "is", "up", "br", "fs", "gc", "gm", "hw", "ip",
    "ir", "jb", "js", "md", "ml", "mr", "ms", "mv", "mx", "nw", "pb", "px", "qs", "sb", "sh", "sp",
    "sq", "ss", "tb", "tg", "tz", "ws",
];

/// Return a minification score for a fully-qualified name.
///
/// * 0 – definitely not minified (known package, primitive, compiler-generated)
/// * 1 – mildly suspicious (mix of readable and suspicious segments)
/// * 2 – likely minified (majority of segments are suspicious)
/// * 3 – almost certainly minified (all relevant segments are single-letter / tiny)
pub(crate) fn minification_score(fqn: &str) -> i32 {
    if fqn.is_empty() {
        return 0;
    }

    let mut normalized = fqn.trim().trim_start_matches('[');

    if let Some(s) = normalized.strip_prefix('L')
        && let Some(s2) = s.strip_suffix(';')
    {
        normalized = s2;
    }
    if normalized.contains('<') {
        normalized = normalized.split('<').next().unwrap_or(normalized);
    }
    if normalized.is_empty() {
        return 0;
    }

    if PRIMITIVE_NAMES
        .iter()
        .any(|name| name.eq_ignore_ascii_case(normalized))
    {
        return 0;
    }

    if fqn.as_bytes().contains(&b'$') {
        for infix in COMPILER_INFIXES {
            if fqn.contains(infix) {
                return 0;
            }
        }
    }

    let is_known_package = |segment: &str| {
        KNOWN_PACKAGES
            .iter()
            .any(|pkg| pkg.eq_ignore_ascii_case(segment))
    };

    // Keep at most the last four relevant segments (nearest the class/method name)
    // in a fixed-size ring buffer without heap allocation.
    let mut last_four = [""; 4];
    let mut total_relevant = 0usize;
    for segment in normalized
        .split(['/', '.', '$'])
        .filter(|s| !s.is_empty())
        .skip_while(|segment| is_known_package(segment))
    {
        last_four[total_relevant & 3] = segment;
        total_relevant += 1;
    }

    if total_relevant == 0 {
        return 0;
    }

    let count_usize = total_relevant.min(4);
    let suspicious: i32 = last_four[..count_usize]
        .iter()
        .map(|s| segment_minification_score(s))
        .sum();
    let count = i32::try_from(count_usize).expect("relevant package segments capped at 4");

    if suspicious == 0 {
        return 0;
    }

    if suspicious >= count * 2 {
        3
    } else if suspicious > count {
        2
    } else {
        1
    }
}

fn segment_minification_score(segment: &str) -> i32 {
    let s = segment.trim().trim_end_matches(';');
    if s.is_empty() {
        return 0;
    }

    if KNOWN_PACKAGES.iter().any(|p| p.eq_ignore_ascii_case(s))
        || PRIMITIVE_NAMES.iter().any(|p| p.eq_ignore_ascii_case(s))
        || COMPILER_PATTERNS.iter().any(|p| p.eq_ignore_ascii_case(s))
    {
        return 0;
    }

    if s.len() == 2
        && KNOWN_SHORT_SEGMENTS
            .iter()
            .any(|p| p.eq_ignore_ascii_case(s))
    {
        return 0;
    }

    if s.bytes().all(|b| b.is_ascii_digit()) {
        return 0;
    }

    if !s.chars().any(char::is_alphabetic) {
        return 0;
    }

    if s.len() == 1 {
        return 2;
    }

    if s.len() == 2 && s.chars().all(char::is_alphanumeric) {
        return 1;
    }

    if s.is_ascii() {
        let bytes = s.as_bytes();
        let alpha_count = bytes.iter().take_while(|b| b.is_ascii_alphabetic()).count();
        if alpha_count <= 2
            && alpha_count > 0
            && bytes[alpha_count..].iter().all(u8::is_ascii_digit)
        {
            return 1;
        }
    } else {
        let lower = s.to_lowercase();
        let bytes = lower.as_bytes();
        let alpha_count = bytes.iter().take_while(|b| b.is_ascii_lowercase()).count();
        if alpha_count <= 2
            && alpha_count > 0
            && bytes[alpha_count..].iter().all(u8::is_ascii_digit)
        {
            return 1;
        }
    }

    0
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct FingerprintRankKey {
    ranking_cost: i32,
    size: u32,
    stability: i32,
    string_count: Reverse<usize>,
    literal_count: Reverse<usize>,
    field_access_count: Reverse<usize>,
    missing_return_type: bool,
    missing_parameters: bool,
}

pub(crate) fn instruction_stability(instr: &InstructionFeature) -> i32 {
    match instr.kind_ref() {
        instruction_feature::Kind::StringConst(_) => -2,
        instruction_feature::Kind::Literal(_) => -1,
        instruction_feature::Kind::MethodCall(kind) => {
            let mut s = 0;
            if !kind.use_this_defining_class {
                s += minification_score(&kind.defining_class);
            }
            s += minification_score(&kind.name);
            for p in &kind.parameters {
                s += minification_score(p);
            }
            s += minification_score(&kind.return_type);
            s
        }
        instruction_feature::Kind::FieldAccess(kind) => {
            let mut s = 0;
            if !kind.use_this_defining_class {
                s += minification_score(&kind.defining_class);
            }
            s += minification_score(&kind.name);
            s += minification_score(&kind.field_type);
            s
        }
        instruction_feature::Kind::NewInstance(kind) => minification_score(&kind.instance_type),
        instruction_feature::Kind::InstanceOf(kind) => minification_score(&kind.instance_type),
        instruction_feature::Kind::CheckCast(kind) => minification_score(&kind.cast_type),
    }
}

pub(crate) fn sort_fingerprints(fps: &mut [MethodFingerprintDto]) {
    fps.sort_by_cached_key(rank_key);
}

pub(crate) fn rank_key(fp: &MethodFingerprintDto) -> FingerprintRankKey {
    let mut stability = 0i32;

    if let Some(ref rt) = fp.return_type {
        stability += minification_score(rt);
    }
    if let Some(params) = fp.parameter_values() {
        for p in params {
            stability += minification_score(p);
        }
    }

    let mut string_count = 0usize;
    let mut literal_count = 0usize;
    let mut field_access_count = 0usize;

    for instr in &fp.instructions {
        stability += instruction_stability(instr);
        match instr.kind_ref() {
            instruction_feature::Kind::StringConst(_) => string_count += 1,
            instruction_feature::Kind::Literal(_) => literal_count += 1,
            instruction_feature::Kind::FieldAccess(_) => field_access_count += 1,
            _ => {}
        }
    }

    FingerprintRankKey {
        ranking_cost: ranking_cost(fp.size, stability, string_count),
        size: fp.size,
        stability,
        string_count: Reverse(string_count),
        literal_count: Reverse(literal_count),
        field_access_count: Reverse(field_access_count),
        missing_return_type: fp.return_type.is_none(),
        missing_parameters: fp.parameters.is_none(),
    }
}

fn ranking_cost(fp_size: u32, stability: i32, string_count: usize) -> i32 {
    const SIZE_WEIGHT: i32 = 3;

    // Bonus on top of stability so multi-string fingerprints outrank terse
    // single-call / parameter-only matches without changing reported size.
    let size = i32::try_from(fp_size).unwrap_or(i32::MAX / SIZE_WEIGHT);
    let string_bonus = i32::try_from(string_count).unwrap_or(i32::MAX);

    size.saturating_mul(SIZE_WEIGHT)
        .saturating_add(stability)
        .saturating_sub(string_bonus)
}
