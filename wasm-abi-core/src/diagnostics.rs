use std::collections::{BTreeMap, BTreeSet};

use crate::model::{
    AnalysisReport, ComponentNode, CoreEntityRef, CoreExport, CoreModuleInfo, Diagnostic,
    DiagnosticSeverity, EntityKind, EntitySignature, FuncSignature, ModuleRole, StringEncoding,
    TargetFeaturePrefix, WiringSource,
};

/// Runs all Canonical ABI contract and cross-module ABI compatibility checks on `report`
/// (Issue #16) and returns diagnostics in deterministic order (`severity`, `code`, `scope`,
/// `message`).
pub fn analyze_report(report: &AnalysisReport) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();

    // Per-Core-module checks (apply to both standalone Core modules and Component-embedded modules).
    let mut reported_realloc_targets: BTreeSet<(String, String)> = BTreeSet::new();
    for module in report.all_core_modules() {
        check_core_module_cabi_realloc(module, &mut diagnostics, &mut reported_realloc_targets);
        check_core_module_target_features(module, &mut diagnostics);
    }

    // Component-level checks (cross-module & Component boundary diagnostics).
    if let Some(root) = &report.root_component {
        check_component_canonical_contracts(root, &mut diagnostics, &mut reported_realloc_targets);
        check_component_string_encodings(root, &mut diagnostics);
        check_component_orphan_cabi_post(root, &mut diagnostics);
        check_component_wasi_version_skew(root, &mut diagnostics);
        check_component_memory_mismatches(root, &mut diagnostics);
        check_component_p1_boundary_leak(root, &mut diagnostics);
        check_component_p1_adapter_anomalies(root, &mut diagnostics);
    }

    sort_and_dedup_diagnostics(&mut diagnostics);
    diagnostics
}

fn sort_and_dedup_diagnostics(diagnostics: &mut Vec<Diagnostic>) {
    diagnostics.sort_by(|a, b| {
        a.severity
            .cmp(&b.severity)
            .then_with(|| a.code.cmp(&b.code))
            .then_with(|| a.scope.cmp(&b.scope))
            .then_with(|| a.message.cmp(&b.message))
            .then_with(|| a.evidence.cmp(&b.evidence))
    });
    diagnostics.dedup();
}

/// Checks if a function signature matches Canonical ABI `cabi_realloc` for 32-bit memory:
/// `(i32, i32, i32, i32) -> i32`.
fn is_valid_realloc32_sig(sig: &FuncSignature) -> bool {
    sig.params.len() == 4
        && sig.params.iter().all(|p| p == "i32")
        && sig.results.len() == 1
        && sig.results[0] == "i32"
}

/// Checks if a function signature matches Canonical ABI `cabi_realloc` for 64-bit (`memory64`)
/// memory: `(i64, i64, i64, i64) -> i64`.
fn is_valid_realloc64_sig(sig: &FuncSignature) -> bool {
    sig.params.len() == 4
        && sig.params.iter().all(|p| p == "i64")
        && sig.results.len() == 1
        && sig.results[0] == "i64"
}

/// Determines whether `sig` is a valid `cabi_realloc` signature for `module`, accounting for
/// `memory32` and `memory64` linear memories.
fn is_valid_module_realloc_sig(module: &CoreModuleInfo, sig: &FuncSignature) -> bool {
    let has_mem32 = module.low_level_abi.memory.has_memory32;
    let has_mem64 = module.has_memory64 || module.low_level_abi.memory.has_memory64;
    if has_mem64 && has_mem32 {
        is_valid_realloc32_sig(sig) || is_valid_realloc64_sig(sig)
    } else if has_mem64 {
        is_valid_realloc64_sig(sig)
    } else {
        is_valid_realloc32_sig(sig)
    }
}

fn expected_realloc_sig_description(module: &CoreModuleInfo) -> &'static str {
    let has_mem32 = module.low_level_abi.memory.has_memory32;
    let has_mem64 = module.has_memory64 || module.low_level_abi.memory.has_memory64;
    if has_mem64 && has_mem32 {
        "(i32, i32, i32, i32) -> i32 or (i64, i64, i64, i64) -> i64"
    } else if has_mem64 {
        "(i64, i64, i64, i64) -> i64"
    } else {
        "(i32, i32, i32, i32) -> i32"
    }
}

/// `ABI001` (Core module export check): validates exported `cabi_realloc` signatures directly.
fn check_core_module_cabi_realloc(
    module: &CoreModuleInfo,
    diagnostics: &mut Vec<Diagnostic>,
    reported_targets: &mut BTreeSet<(String, String)>,
) {
    for export in &module.exports {
        if export.name != "cabi_realloc" {
            continue;
        }
        let expected = expected_realloc_sig_description(module);
        match (&export.kind, &export.signature) {
            (EntityKind::Func, Some(EntitySignature::Func(sig))) => {
                if !is_valid_module_realloc_sig(module, sig) {
                    let actual = EntitySignature::Func(sig.clone()).format_signature();
                    diagnostics.push(Diagnostic {
                        code: "ABI001".to_string(),
                        severity: DiagnosticSeverity::Error,
                        scope: module.path.clone(),
                        message: format!(
                            "exported `cabi_realloc` has invalid signature {actual}; expected {expected}"
                        ),
                        evidence: vec![
                            format!("export: {}::cabi_realloc", module.path),
                            format!("actual: {actual}"),
                            format!("expected: {expected}"),
                        ],
                    });
                    reported_targets.insert((module.path.clone(), export.name.clone()));
                }
            }
            (EntityKind::Func, _) => {}
            (other_kind, _) => {
                diagnostics.push(Diagnostic {
                    code: "ABI001".to_string(),
                    severity: DiagnosticSeverity::Error,
                    scope: module.path.clone(),
                    message: format!(
                        "exported `cabi_realloc` is a {}, not a function with signature {expected}",
                        other_kind.as_str()
                    ),
                    evidence: vec![
                        format!(
                            "export: {}::cabi_realloc ({})",
                            module.path,
                            other_kind.as_str()
                        ),
                        format!("expected: func {expected}"),
                    ],
                });
                reported_targets.insert((module.path.clone(), export.name.clone()));
            }
        }
    }
}

fn resolve_export_in_component<'a>(
    node: &'a ComponentNode,
    entity: &CoreEntityRef,
    expected_kind: EntityKind,
) -> Option<(&'a CoreModuleInfo, &'a CoreExport)> {
    let module = if let Some(path) = &entity.module_path {
        node.core_modules.iter().find(|m| m.path == *path)
    } else if let Some(idx) = entity.module_index {
        node.core_modules.iter().find(|m| m.index == idx)
    } else {
        None
    }?;

    let export = if let Some(name) = &entity.export_name {
        module
            .exports
            .iter()
            .find(|e| e.name == *name && e.kind == expected_kind)
            .or_else(|| module.exports.iter().find(|e| e.name == *name))
    } else {
        module
            .exports
            .iter()
            .find(|e| e.kind == expected_kind && e.index == entity.entity_index)
    }?;

    Some((module, export))
}

fn resolve_canonical_memory_is_64(
    node: &ComponentNode,
    mem_ref: Option<&CoreEntityRef>,
) -> Option<bool> {
    let mem_ref = mem_ref?;
    let (module, export) = resolve_export_in_component(node, mem_ref, EntityKind::Memory)?;
    match &export.signature {
        Some(EntitySignature::Memory(sig)) => Some(sig.memory64),
        _ => module
            .memories
            .get(export.index as usize)
            .map(|sig| sig.memory64),
    }
}

/// `ABI001` (Canonical op check): validates `options.realloc` and `options.post_return` targets
/// referenced by `canon lift` / `canon lower` across the Component tree.
fn check_component_canonical_contracts(
    node: &ComponentNode,
    diagnostics: &mut Vec<Diagnostic>,
    reported_realloc_targets: &mut BTreeSet<(String, String)>,
) {
    for op in &node.canonical_ops {
        if !matches!(op.op.as_str(), "lift" | "lower") {
            continue;
        }

        // Check `options.realloc`
        if let Some(realloc_ref) = &op.options.realloc
            && let Some((module, export)) =
                resolve_export_in_component(node, realloc_ref, EntityKind::Func)
        {
            let target_key = (module.path.clone(), export.name.clone());
            if !reported_realloc_targets.contains(&target_key)
                && let Some(EntitySignature::Func(sig)) = &export.signature
            {
                let mem64_opt = resolve_canonical_memory_is_64(node, op.options.memory.as_ref());
                let (valid, expected) = match mem64_opt {
                    Some(true) => (is_valid_realloc64_sig(sig), "(i64, i64, i64, i64) -> i64"),
                    Some(false) => (is_valid_realloc32_sig(sig), "(i32, i32, i32, i32) -> i32"),
                    None => (
                        is_valid_module_realloc_sig(module, sig),
                        expected_realloc_sig_description(module),
                    ),
                };
                if !valid {
                    let actual = EntitySignature::Func(sig.clone()).format_signature();
                    diagnostics.push(Diagnostic {
                        code: "ABI001".to_string(),
                        severity: DiagnosticSeverity::Error,
                        scope: module.path.clone(),
                        message: format!(
                            "canonical {} realloc function `{}` has invalid signature {actual}; expected {expected}",
                            op.op, export.name
                        ),
                        evidence: vec![
                            format!("canon {}[{}] in {}", op.op, op.index, node.path),
                            format!("realloc: {}::{}", module.path, export.name),
                            format!("actual: {actual}"),
                            format!("expected: {expected}"),
                        ],
                    });
                    reported_realloc_targets.insert(target_key);
                }
            }
        }

        // Check `options.post_return` (must have empty results)
        if let Some(post_ref) = &op.options.post_return
            && let Some((module, export)) =
                resolve_export_in_component(node, post_ref, EntityKind::Func)
            && let Some(EntitySignature::Func(sig)) = &export.signature
            && !sig.results.is_empty()
        {
            let actual = EntitySignature::Func(sig.clone()).format_signature();
            diagnostics.push(Diagnostic {
                code: "ABI001".to_string(),
                severity: DiagnosticSeverity::Error,
                scope: module.path.clone(),
                message: format!(
                    "canonical {} post-return function `{}` must have empty results, got {actual}",
                    op.op, export.name
                ),
                evidence: vec![
                    format!("canon {}[{}] in {}", op.op, op.index, node.path),
                    format!("post-return: {}::{}", module.path, export.name),
                    format!("actual: {actual}"),
                ],
            });
        }
    }

    for nested in &node.nested_components {
        check_component_canonical_contracts(nested, diagnostics, reported_realloc_targets);
    }
}

/// `ABI002`: flags mixed explicit `string_encoding` values across canonical operations within
/// a Component (ignoring `None`).
fn check_component_string_encodings(root: &ComponentNode, diagnostics: &mut Vec<Diagnostic>) {
    let mut by_encoding: BTreeMap<StringEncoding, Vec<String>> = BTreeMap::new();
    let mut scopes: BTreeSet<String> = BTreeSet::new();
    collect_component_string_encodings(root, &mut by_encoding, &mut scopes);

    if by_encoding.len() > 1 {
        let enc_list: Vec<&str> = by_encoding.keys().map(StringEncoding::as_str).collect();
        let scope = if scopes.len() == 1 {
            scopes
                .into_iter()
                .next()
                .unwrap_or_else(|| root.path.clone())
        } else {
            root.path.clone()
        };
        let mut evidence = Vec::new();
        for (enc, refs) in &by_encoding {
            evidence.push(format!("encoding {}: {}", enc.as_str(), refs.join(", ")));
        }
        diagnostics.push(Diagnostic {
            code: "ABI002".to_string(),
            severity: DiagnosticSeverity::Warning,
            scope,
            message: format!(
                "mixed canonical ABI string encodings within component: {}",
                enc_list.join(", ")
            ),
            evidence,
        });
    }
}

fn collect_component_string_encodings(
    node: &ComponentNode,
    by_encoding: &mut BTreeMap<StringEncoding, Vec<String>>,
    scopes: &mut BTreeSet<String>,
) {
    for op in &node.canonical_ops {
        if let Some(enc) = op.options.string_encoding {
            scopes.insert(node.path.clone());
            let detail = if op.associated_modules.is_empty() {
                format!("{} canon {}[{}]", node.path, op.op, op.index)
            } else {
                format!(
                    "{} canon {}[{}] ({})",
                    node.path,
                    op.op,
                    op.index,
                    op.associated_modules.join(", ")
                )
            };
            by_encoding.entry(enc).or_default().push(detail);
        }
    }
    for nested in &node.nested_components {
        collect_component_string_encodings(nested, by_encoding, scopes);
    }
}

/// `ABI003`: flags orphan `cabi_post_*` function exports on Core modules inside a Component
/// that are not referenced by any `canon lift` `options.post_return`.
fn check_component_orphan_cabi_post(node: &ComponentNode, diagnostics: &mut Vec<Diagnostic>) {
    let mut referenced_by_path: BTreeSet<(String, String)> = BTreeSet::new();
    let mut referenced_by_index: BTreeSet<(u32, String)> = BTreeSet::new();
    let mut referenced_unresolved_names: BTreeSet<String> = BTreeSet::new();

    for op in &node.canonical_ops {
        if op.op != "lift" {
            continue;
        }
        let Some(post_ref) = &op.options.post_return else {
            continue;
        };
        if let Some(name) = &post_ref.export_name {
            if let Some(path) = &post_ref.module_path {
                referenced_by_path.insert((path.clone(), name.clone()));
            }
            if let Some(idx) = post_ref.module_index {
                referenced_by_index.insert((idx, name.clone()));
            }
            if post_ref.module_path.is_none() && post_ref.module_index.is_none() {
                referenced_unresolved_names.insert(name.clone());
            }
        }
    }

    for module in &node.core_modules {
        for export in &module.exports {
            if export.kind != EntityKind::Func || !export.name.starts_with("cabi_post_") {
                continue;
            }
            let is_referenced = referenced_by_path
                .contains(&(module.path.clone(), export.name.clone()))
                || referenced_by_index.contains(&(module.index, export.name.clone()))
                || referenced_unresolved_names.contains(&export.name);
            if !is_referenced {
                diagnostics.push(Diagnostic {
                    code: "ABI003".to_string(),
                    severity: DiagnosticSeverity::Warning,
                    scope: module.path.clone(),
                    message: format!(
                        "orphan `{}` export is not referenced by any `canon lift` post-return option",
                        export.name
                    ),
                    evidence: vec![format!("export: {}::{}", module.path, export.name)],
                });
            }
        }
    }

    for nested in &node.nested_components {
        check_component_orphan_cabi_post(nested, diagnostics);
    }
}

/// `WASI001`: flags multiple distinct semver versions of the same `wasi:<package>` within a
/// Component tree.
fn check_component_wasi_version_skew(root: &ComponentNode, diagnostics: &mut Vec<Diagnostic>) {
    // package -> (version -> set of raw interface strings)
    let mut pkg_versions: BTreeMap<String, BTreeMap<String, BTreeSet<String>>> = BTreeMap::new();
    let mut pkg_scopes: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    collect_wasi_package_versions(root, &mut pkg_versions, &mut pkg_scopes);

    for (package, versions) in pkg_versions {
        if versions.len() <= 1 {
            continue;
        }
        let ver_list: Vec<&str> = versions.keys().map(String::as_str).collect();
        let scopes = pkg_scopes.get(&package);
        let scope = match scopes {
            Some(set) if set.len() == 1 => set
                .iter()
                .next()
                .cloned()
                .unwrap_or_else(|| root.path.clone()),
            _ => root.path.clone(),
        };
        let mut evidence = Vec::new();
        for (ver, ifaces) in &versions {
            let joined: Vec<&str> = ifaces.iter().map(String::as_str).collect();
            evidence.push(format!("@{ver}: {}", joined.join(", ")));
        }
        diagnostics.push(Diagnostic {
            code: "WASI001".to_string(),
            severity: DiagnosticSeverity::Warning,
            scope,
            message: format!(
                "multiple semver versions of WASI package `wasi:{package}` are mixed: {}",
                ver_list.join(", ")
            ),
            evidence,
        });
    }
}

fn collect_wasi_package_versions(
    node: &ComponentNode,
    pkg_versions: &mut BTreeMap<String, BTreeMap<String, BTreeSet<String>>>,
    pkg_scopes: &mut BTreeMap<String, BTreeSet<String>>,
) {
    for wit in &node.wit_interfaces {
        if wit.id.namespace.as_deref() != Some("wasi") {
            continue;
        }
        let (Some(package), Some(version)) = (&wit.id.package, &wit.id.version) else {
            continue;
        };
        pkg_versions
            .entry(package.clone())
            .or_default()
            .entry(version.clone())
            .or_default()
            .insert(wit.id.raw.clone());
        pkg_scopes
            .entry(package.clone())
            .or_default()
            .insert(node.path.clone());
    }

    for nested in &node.nested_components {
        collect_wasi_package_versions(nested, pkg_versions, pkg_scopes);
    }
}

/// `MEM001` (`error`) and `MEM002` (`warning`): cross-module linear memory mismatches across Core
/// modules inside a Component.
fn check_component_memory_mismatches(root: &ComponentNode, diagnostics: &mut Vec<Diagnostic>) {
    let mut mem32_modules: Vec<String> = Vec::new();
    let mut mem64_modules: Vec<String> = Vec::new();
    let mut non_shared_modules: Vec<String> = Vec::new();
    let mut shared_modules: Vec<String> = Vec::new();

    collect_component_memory_traits(
        root,
        &mut mem32_modules,
        &mut mem64_modules,
        &mut non_shared_modules,
        &mut shared_modules,
    );

    if !mem32_modules.is_empty() && !mem64_modules.is_empty() {
        diagnostics.push(Diagnostic {
            code: "MEM001".to_string(),
            severity: DiagnosticSeverity::Error,
            scope: root.path.clone(),
            message: "both memory32 and memory64 linear memories are mixed within component"
                .to_string(),
            evidence: vec![
                format!("memory32: {}", mem32_modules.join(", ")),
                format!("memory64: {}", mem64_modules.join(", ")),
            ],
        });
    }

    if !non_shared_modules.is_empty() && !shared_modules.is_empty() {
        diagnostics.push(Diagnostic {
            code: "MEM002".to_string(),
            severity: DiagnosticSeverity::Warning,
            scope: root.path.clone(),
            message: "both non-shared and shared linear memories are mixed within component"
                .to_string(),
            evidence: vec![
                format!("non-shared: {}", non_shared_modules.join(", ")),
                format!("shared: {}", shared_modules.join(", ")),
            ],
        });
    }
}

fn collect_component_memory_traits(
    node: &ComponentNode,
    mem32_modules: &mut Vec<String>,
    mem64_modules: &mut Vec<String>,
    non_shared_modules: &mut Vec<String>,
    shared_modules: &mut Vec<String>,
) {
    for module in &node.core_modules {
        let mut has_m32 = false;
        let mut has_m64 = false;
        let mut has_non_shared = false;
        let mut has_shared = false;

        if !module.low_level_abi.memory.memories.is_empty() {
            for entry in &module.low_level_abi.memory.memories {
                if entry.signature.memory64 {
                    has_m64 = true;
                } else {
                    has_m32 = true;
                }
                if entry.signature.shared {
                    has_shared = true;
                } else {
                    has_non_shared = true;
                }
            }
        } else {
            for sig in &module.memories {
                if sig.memory64 {
                    has_m64 = true;
                } else {
                    has_m32 = true;
                }
                if sig.shared {
                    has_shared = true;
                } else {
                    has_non_shared = true;
                }
            }
        }

        if has_m32 {
            mem32_modules.push(module.path.clone());
        }
        if has_m64 {
            mem64_modules.push(module.path.clone());
        }
        if has_non_shared {
            non_shared_modules.push(module.path.clone());
        }
        if has_shared {
            shared_modules.push(module.path.clone());
        }
    }

    for nested in &node.nested_components {
        collect_component_memory_traits(
            nested,
            mem32_modules,
            mem64_modules,
            non_shared_modules,
            shared_modules,
        );
    }
}

/// `FEAT001` (`error`): checks `target_features` `Disallowed` (`-`) declarations colliding with
/// `observed_features`, and conflicting `+`/`=` vs `-` declarations for the same feature on the
/// same Core module.
fn check_core_module_target_features(module: &CoreModuleInfo, diagnostics: &mut Vec<Diagnostic>) {
    if module.declared_target_features.is_empty() {
        return;
    }

    let observed: BTreeSet<&str> = module
        .observed_features
        .iter()
        .map(String::as_str)
        .collect();
    let mut disallowed: BTreeSet<&str> = BTreeSet::new();
    let mut enabled: BTreeMap<&str, BTreeSet<TargetFeaturePrefix>> = BTreeMap::new();

    for feat in &module.declared_target_features {
        match feat.prefix {
            TargetFeaturePrefix::Disallowed => {
                disallowed.insert(feat.name.as_str());
            }
            TargetFeaturePrefix::Used | TargetFeaturePrefix::Required => {
                enabled
                    .entry(feat.name.as_str())
                    .or_default()
                    .insert(feat.prefix);
            }
        }
    }

    for feat_name in &disallowed {
        if observed.contains(feat_name) {
            diagnostics.push(Diagnostic {
                code: "FEAT001".to_string(),
                severity: DiagnosticSeverity::Error,
                scope: module.path.clone(),
                message: format!(
                    "target_features declares `-{feat_name}` (disallowed), but `{feat_name}` usage was observed in module"
                ),
                evidence: vec![
                    format!("declared: -{feat_name}"),
                    format!("observed: {feat_name}"),
                ],
            });
        }

        if let Some(prefixes) = enabled.get(feat_name) {
            let positive: Vec<String> = prefixes
                .iter()
                .map(|p| format!("{}{feat_name}", p.as_prefix_char()))
                .collect();
            diagnostics.push(Diagnostic {
                code: "FEAT001".to_string(),
                severity: DiagnosticSeverity::Error,
                scope: module.path.clone(),
                message: format!(
                    "target_features contains conflicting declarations for `{feat_name}`: `-{feat_name}` and {}",
                    positive.join(", ")
                ),
                evidence: vec![
                    format!("declared: -{feat_name}"),
                    format!("declared: {}", positive.join(", ")),
                ],
            });
        }
    }
}

fn is_preview1_boundary_name(name: &str) -> bool {
    let base = name.rsplit_once('@').map_or(name, |(left, _)| left);
    let lower = base.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "wasi_snapshot_preview1" | "wasi-snapshot-preview1" | "wasi_unstable" | "wasi-unstable"
    ) || lower.starts_with("wasi_snapshot_preview1/")
        || lower.starts_with("wasi-snapshot-preview1/")
        || lower.starts_with("wasi_unstable/")
        || lower.starts_with("wasi-unstable/")
}

/// `ADAPT001` (`warning`): flags unadapted Preview 1 interfaces (`wasi_snapshot_preview1`,
/// `wasi-snapshot-preview1`, `wasi_unstable`, `wasi-unstable`) exposed on a Component boundary.
fn check_component_p1_boundary_leak(node: &ComponentNode, diagnostics: &mut Vec<Diagnostic>) {
    let mut seen: BTreeSet<(&'static str, String)> = BTreeSet::new();

    for imp in &node.imports {
        if is_preview1_boundary_name(&imp.name) && seen.insert(("import", imp.name.clone())) {
            diagnostics.push(Diagnostic {
                code: "ADAPT001".to_string(),
                severity: DiagnosticSeverity::Warning,
                scope: node.path.clone(),
                message: format!(
                    "unadapted WASI Preview 1 interface `{}` is exposed as a component import",
                    imp.name
                ),
                evidence: vec![format!("component import: {}", imp.name)],
            });
        }
    }

    for exp in &node.exports {
        if is_preview1_boundary_name(&exp.name) && seen.insert(("export", exp.name.clone())) {
            diagnostics.push(Diagnostic {
                code: "ADAPT001".to_string(),
                severity: DiagnosticSeverity::Warning,
                scope: node.path.clone(),
                message: format!(
                    "unadapted WASI Preview 1 interface `{}` is exposed as a component export",
                    exp.name
                ),
                evidence: vec![format!("component export: {}", exp.name)],
            });
        }
    }

    for wit in &node.wit_interfaces {
        let dir = wit.direction.as_str();
        if is_preview1_boundary_name(&wit.id.raw) && seen.insert((dir, wit.id.raw.clone())) {
            diagnostics.push(Diagnostic {
                code: "ADAPT001".to_string(),
                severity: DiagnosticSeverity::Warning,
                scope: node.path.clone(),
                message: format!(
                    "unadapted WASI Preview 1 interface `{}` is exposed as a component {dir}",
                    wit.id.raw
                ),
                evidence: vec![format!("wit {dir}: {}", wit.id.raw)],
            });
        }
    }

    for nested in &node.nested_components {
        check_component_p1_boundary_leak(nested, diagnostics);
    }
}

/// `ADAPT002` (`warning`): flags unused or duplicate Preview 1 adapter modules inside a Component
/// scope.
fn check_component_p1_adapter_anomalies(node: &ComponentNode, diagnostics: &mut Vec<Diagnostic>) {
    let adapters: Vec<&CoreModuleInfo> = node
        .core_modules
        .iter()
        .filter(|m| {
            m.role
                .as_ref()
                .is_some_and(|r| r.role == ModuleRole::Adapter)
        })
        .collect();

    if !adapters.is_empty() {
        let wired_provider_indices: BTreeSet<u32> = node
            .wiring
            .edges
            .iter()
            .filter_map(|edge| match &edge.source {
                WiringSource::CoreModuleExport { module_index, .. }
                    if *module_index != edge.target_module_index =>
                {
                    Some(*module_index)
                }
                _ => None,
            })
            .collect();

        for adapter in &adapters {
            if !wired_provider_indices.contains(&adapter.index) {
                diagnostics.push(Diagnostic {
                    code: "ADAPT002".to_string(),
                    severity: DiagnosticSeverity::Warning,
                    scope: adapter.path.clone(),
                    message: format!(
                        "WASI Preview 1 adapter module `{}` is unused (not wired as a CoreModuleExport provider)",
                        adapter.path
                    ),
                    evidence: vec![format!("unused adapter: {}", adapter.path)],
                });
            }
        }

        if adapters.len() > 1 {
            let paths: Vec<String> = adapters.iter().map(|a| a.path.clone()).collect();
            diagnostics.push(Diagnostic {
                code: "ADAPT002".to_string(),
                severity: DiagnosticSeverity::Warning,
                scope: node.path.clone(),
                message: format!(
                    "duplicate WASI Preview 1 adapter modules ({}) present in component scope",
                    adapters.len()
                ),
                evidence: paths.into_iter().map(|p| format!("adapter: {p}")).collect(),
            });
        }
    }

    for nested in &node.nested_components {
        check_component_p1_adapter_anomalies(nested, diagnostics);
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use super::*;
    use crate::analyze_bytes;

    fn encode_uleb128(mut value: u32, out: &mut Vec<u8>) {
        loop {
            let mut byte = (value & 0x7f) as u8;
            value >>= 7;
            if value != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if value == 0 {
                break;
            }
        }
    }

    fn encode_target_features_payload(entries: &[(u8, &str)]) -> Vec<u8> {
        let mut buf = Vec::new();
        encode_uleb128(entries.len() as u32, &mut buf);
        for &(prefix, name) in entries {
            buf.push(prefix);
            encode_uleb128(name.len() as u32, &mut buf);
            buf.extend_from_slice(name.as_bytes());
        }
        buf
    }

    fn append_custom_section(wasm: &[u8], name: &str, data: &[u8]) -> Vec<u8> {
        let mut content = Vec::new();
        encode_uleb128(name.len() as u32, &mut content);
        content.extend_from_slice(name.as_bytes());
        content.extend_from_slice(data);

        let mut out = wasm.to_vec();
        out.push(0x00);
        encode_uleb128(content.len() as u32, &mut out);
        out.extend_from_slice(&content);
        out
    }

    fn codes(report: &AnalysisReport) -> Vec<(&str, DiagnosticSeverity)> {
        report
            .diagnostics
            .iter()
            .map(|d| (d.code.as_str(), d.severity))
            .collect()
    }

    // -------------------------------------------------------------------------
    // ABI001: cabi_realloc & post_return signature mismatches
    // -------------------------------------------------------------------------

    #[test]
    fn abi001_detects_bad_cabi_realloc_on_core_module_and_accepts_valid_32_and_64() {
        // Abnormal: wrong arity on Core module cabi_realloc
        let bad_wasm = wat::parse_str(
            r#"
            (module
              (memory (export "memory") 1)
              (func (export "cabi_realloc") (param i32 i32) (result i32) i32.const 0)
            )
            "#,
        )
        .expect("valid wat");
        let bad_report = analyze_bytes(&bad_wasm).expect("analyze");
        assert_eq!(
            codes(&bad_report),
            vec![("ABI001", DiagnosticSeverity::Error)]
        );
        assert_eq!(bad_report.summary.diagnostic_count, 1);
        assert_eq!(bad_report.summary.error_count, 1);
        assert!(bad_report.has_errors());
        assert!(!bad_report.has_warnings());

        // Normal (memory32): (i32, i32, i32, i32) -> i32
        let ok32_wasm = wat::parse_str(
            r#"
            (module
              (memory (export "memory") 1)
              (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) i32.const 0)
            )
            "#,
        )
        .expect("valid wat");
        let ok32_report = analyze_bytes(&ok32_wasm).expect("analyze");
        assert!(
            ok32_report.diagnostics.is_empty(),
            "{:?}",
            ok32_report.diagnostics
        );

        // Normal (memory64): (i64, i64, i64, i64) -> i64
        let ok64_wasm = wat::parse_str(
            r#"
            (module
              (memory (export "memory") i64 1)
              (func (export "cabi_realloc") (param i64 i64 i64 i64) (result i64) i64.const 0)
            )
            "#,
        )
        .expect("valid wat");
        let ok64_report = analyze_bytes(&ok64_wasm).expect("analyze");
        assert!(
            ok64_report.diagnostics.is_empty(),
            "{:?}",
            ok64_report.diagnostics
        );

        // Abnormal (memory64 with 32-bit cabi_realloc)
        let bad64_wasm = wat::parse_str(
            r#"
            (module
              (memory (export "memory") i64 1)
              (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) i32.const 0)
            )
            "#,
        )
        .expect("valid wat");
        let bad64_report = analyze_bytes(&bad64_wasm).expect("analyze");
        assert_eq!(
            codes(&bad64_report),
            vec![("ABI001", DiagnosticSeverity::Error)]
        );
    }

    #[test]
    fn abi001_detects_non_func_cabi_realloc_export() {
        let wasm = wat::parse_str(
            r#"
            (module
              (global (export "cabi_realloc") i32 (i32.const 0))
            )
            "#,
        )
        .expect("valid wat");
        let report = analyze_bytes(&wasm).expect("analyze");
        assert_eq!(codes(&report), vec![("ABI001", DiagnosticSeverity::Error)]);
    }

    #[test]
    fn abi001_detects_bad_canonical_options_realloc_and_post_return() {
        // Construct a Component via wasm_encoder where `canon lift` references a custom realloc
        // with wrong signature AND a post-return function that returns a non-empty result (i32).
        let mut m = wasm_encoder::Module::new();
        let mut types = wasm_encoder::TypeSection::new();
        types.ty().function([], [wasm_encoder::ValType::I32]); // 0: () -> i32 (f)
        types
            .ty()
            .function([wasm_encoder::ValType::I32], [wasm_encoder::ValType::I32]); // 1: (i32) -> i32 (bad realloc & bad post_return)
        m.section(&types);
        let mut funcs = wasm_encoder::FunctionSection::new();
        funcs.function(0);
        funcs.function(1);
        funcs.function(1);
        m.section(&funcs);
        let mut mem = wasm_encoder::MemorySection::new();
        mem.memory(wasm_encoder::MemoryType {
            minimum: 1,
            maximum: None,
            memory64: false,
            shared: false,
            page_size_log2: None,
        });
        m.section(&mem);
        let mut exp = wasm_encoder::ExportSection::new();
        exp.export("memory", wasm_encoder::ExportKind::Memory, 0);
        exp.export("f", wasm_encoder::ExportKind::Func, 0);
        exp.export("custom_realloc", wasm_encoder::ExportKind::Func, 1);
        exp.export("cabi_post_f", wasm_encoder::ExportKind::Func, 2);
        m.section(&exp);
        let mut code = wasm_encoder::CodeSection::new();
        for _ in 0..3 {
            let mut body = wasm_encoder::Function::new([]);
            body.instruction(&wasm_encoder::Instruction::I32Const(0));
            body.instruction(&wasm_encoder::Instruction::End);
            code.function(&body);
        }
        m.section(&code);

        let mut comp = wasm_encoder::Component::new();
        comp.section(&wasm_encoder::ModuleSection(&m));
        let mut insts = wasm_encoder::InstanceSection::new();
        insts.instantiate(0, Vec::<(&str, wasm_encoder::ModuleArg)>::new());
        comp.section(&insts);

        let mut aliases = wasm_encoder::ComponentAliasSection::new();
        aliases.alias(wasm_encoder::Alias::CoreInstanceExport {
            instance: 0,
            kind: wasm_encoder::ExportKind::Memory,
            name: "memory",
        });
        aliases.alias(wasm_encoder::Alias::CoreInstanceExport {
            instance: 0,
            kind: wasm_encoder::ExportKind::Func,
            name: "f",
        });
        aliases.alias(wasm_encoder::Alias::CoreInstanceExport {
            instance: 0,
            kind: wasm_encoder::ExportKind::Func,
            name: "custom_realloc",
        });
        aliases.alias(wasm_encoder::Alias::CoreInstanceExport {
            instance: 0,
            kind: wasm_encoder::ExportKind::Func,
            name: "cabi_post_f",
        });
        comp.section(&aliases);

        let mut ctype = wasm_encoder::ComponentTypeSection::new();
        ctype
            .function()
            .params(Vec::<(&str, wasm_encoder::ComponentValType)>::new())
            .result(Some(wasm_encoder::ComponentValType::Primitive(
                wasm_encoder::PrimitiveValType::String,
            )));
        comp.section(&ctype);

        let mut canon = wasm_encoder::CanonicalFunctionSection::new();
        canon.lift(
            0, // core func "f"
            0, // component func type 0
            [
                wasm_encoder::CanonicalOption::Memory(0),
                wasm_encoder::CanonicalOption::Realloc(1),
                wasm_encoder::CanonicalOption::PostReturn(2),
                wasm_encoder::CanonicalOption::UTF8,
            ],
        );
        comp.section(&canon);

        let report = analyze_bytes(&comp.finish()).expect("analyze");
        let abi001: Vec<&Diagnostic> = report
            .diagnostics
            .iter()
            .filter(|d| d.code == "ABI001")
            .collect();
        assert_eq!(abi001.len(), 2, "{:?}", report.diagnostics);
        assert!(abi001.iter().any(|d| d.message.contains("custom_realloc")));
        assert!(abi001.iter().any(|d| d.message.contains("post-return")));
        // cabi_post_f IS referenced so ABI003 must not fire
        assert!(report.diagnostics.iter().all(|d| d.code != "ABI003"));
    }

    // -------------------------------------------------------------------------
    // ABI002: mixed string_encoding
    // -------------------------------------------------------------------------

    #[test]
    fn abi002_detects_mixed_string_encoding_and_allows_consistent_encoding() {
        let mixed_wasm = wat::parse_str(
            r#"
            (component
              (core module $m
                (memory (export "memory") 1)
                (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) i32.const 0)
                (func (export "a") (result i32) i32.const 0)
                (func (export "b") (result i32) i32.const 0)
              )
              (core instance $i (instantiate $m))
              (func (export "a") (result string)
                (canon lift (core func $i "a")
                  (memory (core memory $i "memory"))
                  (realloc (core func $i "cabi_realloc"))
                  string-encoding=utf8))
              (func (export "b") (result string)
                (canon lift (core func $i "b")
                  (memory (core memory $i "memory"))
                  (realloc (core func $i "cabi_realloc"))
                  string-encoding=utf16))
            )
            "#,
        )
        .expect("valid component wat");
        let mixed_report = analyze_bytes(&mixed_wasm).expect("analyze");
        assert_eq!(
            codes(&mixed_report),
            vec![("ABI002", DiagnosticSeverity::Warning)]
        );

        // Normal: explicit utf8 alongside an op with no string_encoding (None)
        let ok_wasm = wat::parse_str(
            r#"
            (component
              (core module $m
                (memory (export "memory") 1)
                (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) i32.const 0)
                (func (export "a") (result i32) i32.const 0)
                (func (export "b") (result i32) i32.const 42)
              )
              (core instance $i (instantiate $m))
              (func (export "a") (result string)
                (canon lift (core func $i "a")
                  (memory (core memory $i "memory"))
                  (realloc (core func $i "cabi_realloc"))
                  string-encoding=utf8))
              (func (export "b") (result s32)
                (canon lift (core func $i "b")))
            )
            "#,
        )
        .expect("valid component wat");
        let ok_report = analyze_bytes(&ok_wasm).expect("analyze");
        assert!(
            ok_report.diagnostics.is_empty(),
            "{:?}",
            ok_report.diagnostics
        );
    }

    // -------------------------------------------------------------------------
    // ABI003: orphan cabi_post_* export
    // -------------------------------------------------------------------------

    #[test]
    fn abi003_detects_orphan_cabi_post_and_allows_referenced_or_standalone() {
        // Abnormal: orphan cabi_post_unused inside Component
        let orphan_wasm = wat::parse_str(
            r#"
            (component
              (core module $m
                (memory (export "memory") 1)
                (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) i32.const 0)
                (func (export "greet") (result i32) i32.const 0)
                (func (export "cabi_post_unused") (param i32) nop)
              )
              (core instance $i (instantiate $m))
              (func (export "greet") (result string)
                (canon lift (core func $i "greet")
                  (memory (core memory $i "memory"))
                  (realloc (core func $i "cabi_realloc"))
                  string-encoding=utf8))
            )
            "#,
        )
        .expect("valid component wat");
        let orphan_report = analyze_bytes(&orphan_wasm).expect("analyze");
        assert_eq!(
            codes(&orphan_report),
            vec![("ABI003", DiagnosticSeverity::Warning)]
        );

        // Normal: referenced cabi_post_greet inside Component
        let ok_wasm = wat::parse_str(
            r#"
            (component
              (core module $m
                (memory (export "memory") 1)
                (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) i32.const 0)
                (func (export "greet") (result i32) i32.const 0)
                (func (export "cabi_post_greet") (param i32) nop)
              )
              (core instance $i (instantiate $m))
              (func (export "greet") (result string)
                (canon lift (core func $i "greet")
                  (memory (core memory $i "memory"))
                  (realloc (core func $i "cabi_realloc"))
                  (post-return (core func $i "cabi_post_greet"))
                  string-encoding=utf8))
            )
            "#,
        )
        .expect("valid component wat");
        let ok_report = analyze_bytes(&ok_wasm).expect("analyze");
        assert!(
            ok_report.diagnostics.is_empty(),
            "{:?}",
            ok_report.diagnostics
        );

        // Normal: standalone Core module with cabi_post_* is NOT flagged
        let standalone_wasm = wat::parse_str(
            r#"
            (module
              (func (export "cabi_post_greet") (param i32) nop)
            )
            "#,
        )
        .expect("valid core wat");
        let standalone_report = analyze_bytes(&standalone_wasm).expect("analyze");
        assert!(
            standalone_report.diagnostics.is_empty(),
            "{:?}",
            standalone_report.diagnostics
        );
    }

    // -------------------------------------------------------------------------
    // WASI001: WASI package semver version skew
    // -------------------------------------------------------------------------

    #[test]
    fn wasi001_detects_package_version_skew_and_allows_consistent_versions() {
        // Abnormal: same wasi:io package, different interfaces & versions (@0.2.0 vs @0.2.2)
        let skew_wasm = wat::parse_str(
            r#"
            (component
              (import "wasi:io/streams@0.2.0" (instance (export "write" (func))))
              (import "wasi:io/poll@0.2.2" (instance (export "poll" (func))))
            )
            "#,
        )
        .expect("valid component wat");
        let skew_report = analyze_bytes(&skew_wasm).expect("analyze");
        assert_eq!(
            codes(&skew_report),
            vec![("WASI001", DiagnosticSeverity::Warning)]
        );
        assert!(skew_report.diagnostics[0].message.contains("wasi:io"));

        // Normal: same version for same package, different packages can have different versions
        let ok_wasm = wat::parse_str(
            r#"
            (component
              (import "wasi:io/streams@0.2.0" (instance (export "write" (func))))
              (import "wasi:io/poll@0.2.0" (instance (export "poll" (func))))
              (import "wasi:cli/stdout@0.3.0" (instance (export "write" (func))))
              (import "acme:demo/foo@0.1.0" (instance (export "a" (func))))
              (import "acme:demo/bar@0.2.0" (instance (export "b" (func))))
            )
            "#,
        )
        .expect("valid component wat");
        let ok_report = analyze_bytes(&ok_wasm).expect("analyze");
        assert!(
            ok_report.diagnostics.is_empty(),
            "{:?}",
            ok_report.diagnostics
        );
    }

    // -------------------------------------------------------------------------
    // MEM001: memory32 + memory64 mixed in Component
    // -------------------------------------------------------------------------

    #[test]
    fn mem001_detects_memory32_and_memory64_mix_in_component_and_allows_uniform_or_standalone() {
        // Abnormal: valid Component mixing a memory32 Core module and a memory64 Core module
        let mixed_wasm = wat::parse_str(
            r#"
            (component
              (core module $m32
                (memory (export "memory") 1 4)
                (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) i32.const 0)
                (func (export "a") (result i32) i32.const 1)
              )
              (core module $m64
                (memory (export "memory") i64 1 4)
                (func (export "cabi_realloc") (param i64 i64 i64 i64) (result i64) i64.const 0)
                (func (export "b") (result i32) i32.const 2)
              )
              (core instance $i32 (instantiate $m32))
              (core instance $i64 (instantiate $m64))
              (func (export "a") (result s32) (canon lift (core func $i32 "a")))
              (func (export "b") (result s32) (canon lift (core func $i64 "b")))
            )
            "#,
        )
        .expect("valid component wat");
        let mixed_report = analyze_bytes(&mixed_wasm).expect("analyze");
        assert_eq!(
            codes(&mixed_report),
            vec![("MEM001", DiagnosticSeverity::Error)]
        );
        assert!(mixed_report.summary.has_memory64);

        // Normal: all modules memory32
        let ok32_wasm = wat::parse_str(
            r#"
            (component
              (core module $m0 (memory (export "memory") 1 4))
              (core module $m1 (memory (export "memory") 1 4))
            )
            "#,
        )
        .expect("valid component wat");
        assert!(
            analyze_bytes(&ok32_wasm)
                .expect("analyze")
                .diagnostics
                .is_empty()
        );

        // Normal: all modules memory64
        let ok64_wasm = wat::parse_str(
            r#"
            (component
              (core module $m0 (memory (export "memory") i64 1 4))
              (core module $m1 (memory (export "memory") i64 1 4))
            )
            "#,
        )
        .expect("valid component wat");
        assert!(
            analyze_bytes(&ok64_wasm)
                .expect("analyze")
                .diagnostics
                .is_empty()
        );

        // Normal: standalone Core module with multi-memory (memory32 + memory64) is NOT flagged
        let standalone_multi = wat::parse_str(
            r#"
            (module
              (memory (export "m32") 1 4)
              (memory (export "m64") i64 1 2)
            )
            "#,
        )
        .expect("valid core wat");
        assert!(
            analyze_bytes(&standalone_multi)
                .expect("analyze")
                .diagnostics
                .is_empty()
        );
    }

    // -------------------------------------------------------------------------
    // MEM002: non-shared + shared linear memories mixed in Component
    // -------------------------------------------------------------------------

    #[test]
    fn mem002_detects_shared_and_non_shared_mix_in_component_and_allows_uniform() {
        let mixed_wasm = wat::parse_str(
            r#"
            (component
              (core module $m0 (memory (export "memory") 1 4))
              (core module $m1 (memory (export "memory") 1 4 shared))
            )
            "#,
        )
        .expect("valid component wat");
        let mixed_report = analyze_bytes(&mixed_wasm).expect("analyze");
        assert_eq!(
            codes(&mixed_report),
            vec![("MEM002", DiagnosticSeverity::Warning)]
        );

        // Normal: all shared
        let all_shared = wat::parse_str(
            r#"
            (component
              (core module $m0 (memory (export "memory") 1 4 shared))
              (core module $m1 (memory (export "memory") 1 4 shared))
            )
            "#,
        )
        .expect("valid component wat");
        assert!(
            analyze_bytes(&all_shared)
                .expect("analyze")
                .diagnostics
                .is_empty()
        );
    }

    // -------------------------------------------------------------------------
    // FEAT001: target_features disallowed vs observed, and conflicting +/-
    // -------------------------------------------------------------------------

    #[test]
    fn feat001_detects_disallowed_vs_observed_and_conflicting_declarations() {
        // Abnormal 1: declares -simd128 and +tail-call while executing v128.const (no tail-call)
        let base = wat::parse_str(
            r#"
            (module
              (func (export "simd_op") (result i32)
                v128.const i32x4 1 2 3 4
                i32x4.extract_lane 0
              )
            )
            "#,
        )
        .expect("valid wat");
        let tf = encode_target_features_payload(&[(b'-', "simd128"), (b'+', "tail-call")]);
        let bad_wasm = append_custom_section(&base, "target_features", &tf);
        let bad_report = analyze_bytes(&bad_wasm).expect("analyze");
        // Only -simd128 collides; +tail-call without observed ops must NOT fire.
        assert_eq!(
            codes(&bad_report),
            vec![("FEAT001", DiagnosticSeverity::Error)]
        );
        assert!(bad_report.diagnostics[0].message.contains("-simd128"));

        // Abnormal 2: conflicting +simd128 and -simd128 declarations on same module
        let conflict_tf =
            encode_target_features_payload(&[(b'+', "bulk-memory"), (b'-', "bulk-memory")]);
        let empty_base = wat::parse_str("(module)").expect("valid wat");
        let conflict_wasm = append_custom_section(&empty_base, "target_features", &conflict_tf);
        let conflict_report = analyze_bytes(&conflict_wasm).expect("analyze");
        assert_eq!(
            codes(&conflict_report),
            vec![("FEAT001", DiagnosticSeverity::Error)]
        );
        assert!(
            conflict_report.diagnostics[0]
                .message
                .contains("conflicting")
        );

        // Normal 1: declares +simd128, -atomics, observes simd128 only
        let ok_tf = encode_target_features_payload(&[(b'+', "simd128"), (b'-', "atomics")]);
        let ok_wasm = append_custom_section(&base, "target_features", &ok_tf);
        let ok_report = analyze_bytes(&ok_wasm).expect("analyze");
        assert!(
            ok_report.diagnostics.is_empty(),
            "{:?}",
            ok_report.diagnostics
        );

        // Normal 2: stripped module (no target_features custom section) with simd128
        let stripped_report = analyze_bytes(&base).expect("analyze");
        assert!(
            stripped_report.diagnostics.is_empty(),
            "{:?}",
            stripped_report.diagnostics
        );
    }

    // -------------------------------------------------------------------------
    // ADAPT001: unadapted Preview 1 interface on Component boundary
    // -------------------------------------------------------------------------

    #[test]
    fn adapt001_detects_p1_boundary_leak_and_allows_wit_wasi_0_2() {
        let leaked_wasm = wat::parse_str(
            r#"
            (component
              (import "wasi-snapshot-preview1" (instance (export "fd-write" (func))))
            )
            "#,
        )
        .expect("valid component wat");
        let leaked_report = analyze_bytes(&leaked_wasm).expect("analyze");
        assert_eq!(
            codes(&leaked_report),
            vec![("ADAPT001", DiagnosticSeverity::Warning)]
        );

        let unstable_wasm = wat::parse_str(
            r#"
            (component
              (import "wasi-unstable" (instance (export "fd-write" (func))))
            )
            "#,
        )
        .expect("valid component wat");
        let unstable_report = analyze_bytes(&unstable_wasm).expect("analyze");
        assert_eq!(
            codes(&unstable_report),
            vec![("ADAPT001", DiagnosticSeverity::Warning)]
        );

        // Normal: WASI 0.2 interface on boundary
        let clean_wasm = wat::parse_str(
            r#"
            (component
              (import "wasi:cli/stdout@0.2.0" (instance (export "get-stdout" (func))))
            )
            "#,
        )
        .expect("valid component wat");
        let clean_report = analyze_bytes(&clean_wasm).expect("analyze");
        assert!(
            clean_report.diagnostics.is_empty(),
            "{:?}",
            clean_report.diagnostics
        );
    }

    // -------------------------------------------------------------------------
    // ADAPT002: unused or duplicate Preview 1 adapter modules
    // -------------------------------------------------------------------------

    fn build_adapter_core_module() -> wasm_encoder::Module {
        let mut m = wasm_encoder::Module::new();
        let mut types = wasm_encoder::TypeSection::new();
        types
            .ty()
            .function([wasm_encoder::ValType::I32], [wasm_encoder::ValType::I32]);
        m.section(&types);
        let mut funcs = wasm_encoder::FunctionSection::new();
        funcs.function(0);
        m.section(&funcs);
        let mut exports = wasm_encoder::ExportSection::new();
        exports.export("fd_write", wasm_encoder::ExportKind::Func, 0);
        m.section(&exports);
        let mut code = wasm_encoder::CodeSection::new();
        let mut body = wasm_encoder::Function::new([]);
        body.instruction(&wasm_encoder::Instruction::I32Const(0));
        body.instruction(&wasm_encoder::Instruction::End);
        code.function(&body);
        m.section(&code);
        let mut prods = wasm_encoder::ProducersSection::new();
        let mut proc_by = wasm_encoder::ProducersField::new();
        proc_by.value("wit-component:adapter", "0.1.0");
        prods.field("processed-by", &proc_by);
        m.section(&prods);
        m
    }

    #[test]
    fn adapt002_detects_unused_and_duplicate_adapters_and_allows_single_used_adapter() {
        // Abnormal 1: single unused adapter
        let adapter1 = build_adapter_core_module();
        let mut comp_unused = wasm_encoder::Component::new();
        comp_unused.section(&wasm_encoder::ModuleSection(&adapter1));
        let mut insts = wasm_encoder::InstanceSection::new();
        insts.instantiate(0, Vec::<(&str, wasm_encoder::ModuleArg)>::new());
        comp_unused.section(&insts);
        let unused_report = analyze_bytes(&comp_unused.finish()).expect("analyze");
        assert_eq!(
            codes(&unused_report),
            vec![("ADAPT002", DiagnosticSeverity::Warning)]
        );
        assert!(unused_report.diagnostics[0].message.contains("unused"));

        // Abnormal 2: two duplicate adapters (both unused -> 2 unused + 1 duplicate = 3 ADAPT002)
        let adapter2 = build_adapter_core_module();
        let mut comp_dup = wasm_encoder::Component::new();
        comp_dup.section(&wasm_encoder::ModuleSection(&adapter1));
        comp_dup.section(&wasm_encoder::ModuleSection(&adapter2));
        let mut dup_insts = wasm_encoder::InstanceSection::new();
        dup_insts.instantiate(0, Vec::<(&str, wasm_encoder::ModuleArg)>::new());
        dup_insts.instantiate(1, Vec::<(&str, wasm_encoder::ModuleArg)>::new());
        comp_dup.section(&dup_insts);
        let dup_report = analyze_bytes(&comp_dup.finish()).expect("analyze");
        assert!(
            dup_report
                .diagnostics
                .iter()
                .any(|d| d.code == "ADAPT002" && d.message.contains("duplicate")),
            "{:?}",
            dup_report.diagnostics
        );
        assert!(
            dup_report
                .diagnostics
                .iter()
                .any(|d| d.code == "ADAPT002" && d.message.contains("unused")),
            "{:?}",
            dup_report.diagnostics
        );

        // Normal: 1 adapter wired as a CoreModuleExport provider to a user module
        let mut user = wasm_encoder::Module::new();
        let mut utypes = wasm_encoder::TypeSection::new();
        utypes
            .ty()
            .function([wasm_encoder::ValType::I32], [wasm_encoder::ValType::I32]);
        user.section(&utypes);
        let mut uimports = wasm_encoder::ImportSection::new();
        uimports.import(
            "wasi_snapshot_preview1",
            "fd_write",
            wasm_encoder::EntityType::Function(0),
        );
        user.section(&uimports);
        let mut comp_ok = wasm_encoder::Component::new();
        comp_ok.section(&wasm_encoder::ModuleSection(&adapter1));
        comp_ok.section(&wasm_encoder::ModuleSection(&user));
        let mut ok_insts = wasm_encoder::InstanceSection::new();
        ok_insts.instantiate(0, Vec::<(&str, wasm_encoder::ModuleArg)>::new());
        ok_insts.instantiate(
            1,
            [(
                "wasi_snapshot_preview1",
                wasm_encoder::ModuleArg::Instance(0),
            )],
        );
        comp_ok.section(&ok_insts);
        let ok_report = analyze_bytes(&comp_ok.finish()).expect("analyze");
        assert!(
            ok_report.diagnostics.is_empty(),
            "{:?}",
            ok_report.diagnostics
        );
    }

    // -------------------------------------------------------------------------
    // Compound multi-diagnostic & deterministic ordering
    // -------------------------------------------------------------------------

    #[test]
    fn compound_diagnostics_are_deterministically_sorted_error_then_warning() {
        // Combine ABI001 (error), MEM001 (error), ABI002 (warning), ABI003 (warning),
        // MEM002 (warning), WASI001 (warning), FEAT001 (error).
        let mut m0 = wasm_encoder::Module::new();
        let mut t0 = wasm_encoder::TypeSection::new();
        t0.ty().function(
            [wasm_encoder::ValType::I32, wasm_encoder::ValType::I32],
            [wasm_encoder::ValType::I32],
        ); // 0: bad cabi_realloc
        t0.ty().function(
            [
                wasm_encoder::ValType::I32,
                wasm_encoder::ValType::I32,
                wasm_encoder::ValType::I32,
                wasm_encoder::ValType::I32,
            ],
            [wasm_encoder::ValType::I32],
        ); // 1: valid realloc
        t0.ty().function([], [wasm_encoder::ValType::I32]); // 2: () -> i32
        t0.ty().function([wasm_encoder::ValType::I32], []); // 3: (i32) -> ()
        m0.section(&t0);
        let mut f0 = wasm_encoder::FunctionSection::new();
        f0.function(0);
        f0.function(1);
        f0.function(2);
        f0.function(3);
        m0.section(&f0);
        let mut mem0 = wasm_encoder::MemorySection::new();
        mem0.memory(wasm_encoder::MemoryType {
            minimum: 1,
            maximum: Some(4),
            memory64: false,
            shared: false,
            page_size_log2: None,
        });
        m0.section(&mem0);
        let mut exp0 = wasm_encoder::ExportSection::new();
        exp0.export("memory", wasm_encoder::ExportKind::Memory, 0);
        exp0.export("cabi_realloc", wasm_encoder::ExportKind::Func, 0);
        exp0.export("real_realloc", wasm_encoder::ExportKind::Func, 1);
        exp0.export("f", wasm_encoder::ExportKind::Func, 2);
        exp0.export("cabi_post_orphan", wasm_encoder::ExportKind::Func, 3);
        m0.section(&exp0);
        let mut code0 = wasm_encoder::CodeSection::new();
        for _ in 0..3 {
            let mut b = wasm_encoder::Function::new([]);
            b.instruction(&wasm_encoder::Instruction::I32Const(0));
            b.instruction(&wasm_encoder::Instruction::End);
            code0.function(&b);
        }
        let mut post_b = wasm_encoder::Function::new([]);
        post_b.instruction(&wasm_encoder::Instruction::End);
        code0.function(&post_b);
        m0.section(&code0);

        let mut m1 = wasm_encoder::Module::new();
        let mut mem1 = wasm_encoder::MemorySection::new();
        mem1.memory(wasm_encoder::MemoryType {
            minimum: 1,
            maximum: Some(4),
            memory64: true,
            shared: true,
            page_size_log2: None,
        });
        m1.section(&mem1);
        let tf1 = encode_target_features_payload(&[(b'-', "memory64")]);
        m1.section(&wasm_encoder::CustomSection {
            name: Cow::Borrowed("target_features"),
            data: Cow::Borrowed(&tf1),
        });

        let mut comp = wasm_encoder::Component::new();
        comp.section(&wasm_encoder::ModuleSection(&m0));
        comp.section(&wasm_encoder::ModuleSection(&m1));
        let bytes = comp.finish();

        let report1 = analyze_bytes(&bytes).expect("analyze 1");
        let report2 = analyze_bytes(&bytes).expect("analyze 2");
        assert_eq!(report1.diagnostics, report2.diagnostics);

        let got = codes(&report1);
        assert_eq!(
            got,
            vec![
                ("ABI001", DiagnosticSeverity::Error),
                ("FEAT001", DiagnosticSeverity::Error),
                ("MEM001", DiagnosticSeverity::Error),
                ("ABI003", DiagnosticSeverity::Warning),
                ("MEM002", DiagnosticSeverity::Warning),
            ]
        );
        assert_eq!(report1.summary.diagnostic_count, 5);
        assert_eq!(report1.summary.error_count, 3);
        assert_eq!(report1.summary.warning_count, 2);
        assert_eq!(report1.summary.info_count, 0);

        // Verify DiagnosticSeverity Display & serde roundtrip
        assert_eq!(DiagnosticSeverity::Error.to_string(), "error");
        assert_eq!(DiagnosticSeverity::Warning.to_string(), "warning");
        assert_eq!(DiagnosticSeverity::Info.to_string(), "info");
        let json = serde_json::to_string(&report1).expect("serialize");
        let decoded: AnalysisReport = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, report1);

        // Verify #[serde(default)] backwards compatibility when diagnostics/summary counts omitted
        let mut val: serde_json::Value = serde_json::to_value(&report1).expect("to_value");
        let obj = val.as_object_mut().expect("report object");
        obj.remove("diagnostics");
        let summary_obj = obj
            .get_mut("summary")
            .and_then(|v| v.as_object_mut())
            .expect("summary object");
        summary_obj.remove("diagnostic_count");
        summary_obj.remove("error_count");
        summary_obj.remove("warning_count");
        summary_obj.remove("info_count");
        let legacy: AnalysisReport =
            serde_json::from_value(val).expect("deserialize legacy report");
        assert!(legacy.diagnostics.is_empty());
        assert_eq!(legacy.summary.diagnostic_count, 0);
    }

    #[test]
    fn nested_component_abi002_wasi001_adapt001_export_and_duplicate_used_adapters() {
        // Nested components mixing utf8 + latin1+utf16 and wasi:io@0.2.0 + wasi:io@0.2.1,
        // plus component export leaking wasi-snapshot-preview1.
        let wasm = wat::parse_str(
            r#"
            (component
              (import "wasi-snapshot-preview1" (instance $p1))
              (export "wasi-unstable" (instance $p1))
              (component $c0
                (import "wasi:io/streams@0.2.0" (instance (export "write" (func))))
                (core module $m
                  (memory (export "memory") 1)
                  (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) i32.const 0)
                  (func (export "a") (result i32) i32.const 0)
                )
                (core instance $i (instantiate $m))
                (func (export "a") (result string)
                  (canon lift (core func $i "a")
                    (memory (core memory $i "memory"))
                    (realloc (core func $i "cabi_realloc"))
                    string-encoding=utf8))
              )
              (component $c1
                (import "wasi:io/poll@0.2.1" (instance (export "poll" (func))))
                (core module $m
                  (memory (export "memory") 1)
                  (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) i32.const 0)
                  (func (export "b") (result i32) i32.const 0)
                )
                (core instance $i (instantiate $m))
                (func (export "b") (result string)
                  (canon lift (core func $i "b")
                    (memory (core memory $i "memory"))
                    (realloc (core func $i "cabi_realloc"))
                    string-encoding=latin1+utf16))
              )
            )
            "#,
        )
        .expect("valid nested component wat");
        let report = analyze_bytes(&wasm).expect("analyze");
        assert!(
            report.diagnostics.iter().any(|d| d.code == "ABI002"),
            "{:?}",
            report.diagnostics
        );
        assert!(
            report.diagnostics.iter().any(|d| d.code == "WASI001"),
            "{:?}",
            report.diagnostics
        );
        let adapt001: Vec<&Diagnostic> = report
            .diagnostics
            .iter()
            .filter(|d| d.code == "ADAPT001")
            .collect();
        assert_eq!(adapt001.len(), 2, "{:?}", adapt001);
        assert!(adapt001.iter().any(|d| d.message.contains("import")));
        assert!(adapt001.iter().any(|d| d.message.contains("export")));

        // Duplicate USED adapters: both adapters wired to a user module -> only duplicate ADAPT002
        let adapter1 = build_adapter_core_module();
        let adapter2 = build_adapter_core_module();
        let mut user = wasm_encoder::Module::new();
        let mut utypes = wasm_encoder::TypeSection::new();
        utypes
            .ty()
            .function([wasm_encoder::ValType::I32], [wasm_encoder::ValType::I32]);
        user.section(&utypes);
        let mut uimports = wasm_encoder::ImportSection::new();
        uimports.import(
            "wasi_snapshot_preview1",
            "fd_write",
            wasm_encoder::EntityType::Function(0),
        );
        uimports.import(
            "wasi_unstable",
            "fd_write",
            wasm_encoder::EntityType::Function(0),
        );
        user.section(&uimports);

        let mut comp = wasm_encoder::Component::new();
        comp.section(&wasm_encoder::ModuleSection(&adapter1));
        comp.section(&wasm_encoder::ModuleSection(&adapter2));
        comp.section(&wasm_encoder::ModuleSection(&user));
        let mut insts = wasm_encoder::InstanceSection::new();
        insts.instantiate(0, Vec::<(&str, wasm_encoder::ModuleArg)>::new());
        insts.instantiate(1, Vec::<(&str, wasm_encoder::ModuleArg)>::new());
        insts.instantiate(
            2,
            [
                (
                    "wasi_snapshot_preview1",
                    wasm_encoder::ModuleArg::Instance(0),
                ),
                ("wasi_unstable", wasm_encoder::ModuleArg::Instance(1)),
            ],
        );
        comp.section(&insts);
        let dup_used = analyze_bytes(&comp.finish()).expect("analyze");
        assert_eq!(
            codes(&dup_used),
            vec![("ADAPT002", DiagnosticSeverity::Warning)]
        );
        assert!(dup_used.diagnostics[0].message.contains("duplicate"));

        // Conflicting =required and -disallowed in target_features
        let req_conflict_tf =
            encode_target_features_payload(&[(b'=', "simd128"), (b'-', "simd128")]);
        let empty = wat::parse_str("(module)").expect("wat");
        let req_conflict = append_custom_section(&empty, "target_features", &req_conflict_tf);
        let req_report = analyze_bytes(&req_conflict).expect("analyze");
        assert_eq!(
            codes(&req_report),
            vec![("FEAT001", DiagnosticSeverity::Error)]
        );
    }
}
