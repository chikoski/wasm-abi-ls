use std::collections::BTreeSet;

use serde::Serialize;
use wasm_abi_core::model::AnalysisReport;
use wasm_abi_core::{
    AbiProfile, ComponentNode, CoreModuleInfo, DiagnosticSeverity, ModuleRole, WiringSource,
    WitInterfaceId,
};

/// Active filter options derived from CLI flags.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FilterOptions {
    pub module: Option<String>,
    pub interface: Option<String>,
    pub abi: Option<AbiProfile>,
    pub hide_shims: bool,
    pub hide_adapters: bool,
    pub only_warnings: bool,
}

impl FilterOptions {
    /// Returns true if any filter flag is active.
    pub fn is_active(&self) -> bool {
        self.has_module_filter() || self.only_warnings
    }

    /// Returns true if any module-level filter flag is active.
    pub fn has_module_filter(&self) -> bool {
        self.module.is_some()
            || self.interface.is_some()
            || self.abi.is_some()
            || self.hide_shims
            || self.hide_adapters
    }
}

/// Summary metadata about what was matched or hidden by filtering.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct FilterSummary {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interface: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub abi: Option<AbiProfile>,
    pub hide_shims: bool,
    pub hide_adapters: bool,
    pub only_warnings: bool,
    pub total_core_modules: usize,
    pub matched_core_modules: usize,
    pub hidden_shims: usize,
    pub hidden_adapters: usize,
    pub total_diagnostics: usize,
    pub matched_diagnostics: usize,
    pub hidden_info_diagnostics: usize,
}

/// Output of applying filters to an `AnalysisReport`.
#[derive(Debug, Clone)]
pub struct FilteredReport {
    pub report: AnalysisReport,
    pub summary: FilterSummary,
    pub active: bool,
}

/// Error returned when an active filter matches zero core modules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoMatchingModulesError {
    pub message: String,
}

impl std::fmt::Display for NoMatchingModulesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for NoMatchingModulesError {}

/// Applies CLI filtering options to `report` without breaking component hierarchy consistency.
pub fn apply_filters(
    report: &AnalysisReport,
    options: &FilterOptions,
) -> Result<FilteredReport, NoMatchingModulesError> {
    let total_core_modules = report.all_core_modules().len();
    let total_diagnostics = report.diagnostics.len();

    if !options.is_active() {
        return Ok(FilteredReport {
            report: report.clone(),
            summary: FilterSummary {
                total_core_modules,
                matched_core_modules: total_core_modules,
                total_diagnostics,
                matched_diagnostics: total_diagnostics,
                ..FilterSummary::default()
            },
            active: false,
        });
    }

    let mut summary = FilterSummary {
        module: options.module.clone(),
        interface: options.interface.clone(),
        abi: options.abi,
        hide_shims: options.hide_shims,
        hide_adapters: options.hide_adapters,
        only_warnings: options.only_warnings,
        total_core_modules,
        matched_core_modules: 0,
        hidden_shims: 0,
        hidden_adapters: 0,
        total_diagnostics,
        matched_diagnostics: 0,
        hidden_info_diagnostics: 0,
    };

    let original_module_paths: BTreeSet<String> = report
        .all_core_modules()
        .into_iter()
        .map(|m| m.path.clone())
        .collect();
    let original_component_paths: BTreeSet<String> = report
        .all_components()
        .into_iter()
        .map(|c| c.path.clone())
        .collect();

    let mut filtered = report.clone();
    let interface_matched_modules = options
        .interface
        .as_deref()
        .map(|query| collect_interface_matched_modules(&filtered, query));

    if options.has_module_filter() {
        if let Some(module) = &filtered.core_module
            && !matches_standalone_module(
                module,
                options,
                interface_matched_modules.as_ref(),
                &mut summary,
            )
        {
            filtered.core_module = None;
        }

        if let Some(root) = filtered.root_component.as_mut() {
            filter_component_node(
                root,
                options,
                interface_matched_modules.as_ref(),
                &mut summary,
            );
        }
    }

    let visible_module_paths: BTreeSet<String> = filtered
        .all_core_modules()
        .into_iter()
        .map(|m| m.path.clone())
        .collect();
    let visible_component_paths: BTreeSet<String> = filtered
        .all_components()
        .into_iter()
        .map(|c| c.path.clone())
        .collect();

    if options.has_module_filter() {
        filtered.diagnostics.retain(|diag| {
            if original_module_paths.contains(&diag.scope) {
                return visible_module_paths.contains(&diag.scope);
            }
            if original_component_paths.contains(&diag.scope) {
                return visible_component_paths.contains(&diag.scope);
            }
            true
        });
    }

    if options.only_warnings {
        let mut kept = Vec::with_capacity(filtered.diagnostics.len());
        for diag in std::mem::take(&mut filtered.diagnostics) {
            if diag.severity == DiagnosticSeverity::Info {
                summary.hidden_info_diagnostics += 1;
            } else {
                kept.push(diag);
            }
        }
        filtered.diagnostics = kept;
    }

    filtered.recompute_summary();
    let matched_core_modules = filtered.all_core_modules().len();
    summary.matched_core_modules = matched_core_modules;
    summary.matched_diagnostics = filtered.diagnostics.len();

    if options.has_module_filter() && matched_core_modules == 0 {
        return Err(NoMatchingModulesError {
            message: describe_no_match(options),
        });
    }

    Ok(FilteredReport {
        report: filtered,
        summary,
        active: true,
    })
}

fn describe_no_match(options: &FilterOptions) -> String {
    let mut clauses = Vec::new();
    if let Some(m) = &options.module {
        clauses.push(format!("--module '{m}'"));
    }
    if let Some(iface) = &options.interface {
        clauses.push(format!("--interface '{iface}'"));
    }
    if let Some(abi) = options.abi {
        clauses.push(format!("--abi '{abi}'"));
    }
    if options.hide_shims {
        clauses.push("--hide-shims".to_string());
    }
    if options.hide_adapters {
        clauses.push("--hide-adapters".to_string());
    }
    format!("no modules matched filter ({})", clauses.join(", "))
}

fn matches_module_selector(module: &CoreModuleInfo, selector: &str) -> bool {
    if module.path == selector {
        return true;
    }
    if let Ok(idx) = selector.parse::<u32>()
        && module.index == idx
    {
        return true;
    }
    if let Some(name) = &module.name {
        if name == selector {
            return true;
        }
        if let Some(stripped) = selector.strip_prefix('$')
            && name == stripped
        {
            return true;
        }
    }
    false
}

fn is_hidden_by_role(
    module: &CoreModuleInfo,
    options: &FilterOptions,
    summary: &mut FilterSummary,
) -> bool {
    let Some(role_info) = &module.role else {
        return false;
    };
    match role_info.role {
        ModuleRole::Shim if options.hide_shims => {
            summary.hidden_shims += 1;
            true
        }
        ModuleRole::Adapter if options.hide_adapters => {
            summary.hidden_adapters += 1;
            true
        }
        _ => false,
    }
}

fn collect_interface_matched_modules(report: &AnalysisReport, query: &str) -> BTreeSet<String> {
    let mut matched = BTreeSet::new();
    for module in report.all_core_modules() {
        if module
            .wit_interfaces
            .iter()
            .any(|iface| iface.id.matches_query(query))
        {
            matched.insert(module.path.clone());
        }
    }
    for component in report.all_components() {
        for mapping in &component.wit_mappings {
            if mapping.interface.matches_query(query) {
                matched.insert(mapping.module_path.clone());
            }
        }
        for rel in &component.logical_wit_relations {
            if WitInterfaceId::parse(&rel.interface_id).matches_query(query) {
                matched.insert(rel.user_module_path.clone());
            }
        }
    }
    matched
}

fn matches_standalone_module(
    module: &CoreModuleInfo,
    options: &FilterOptions,
    interface_matched_modules: Option<&BTreeSet<String>>,
    summary: &mut FilterSummary,
) -> bool {
    if is_hidden_by_role(module, options, summary) {
        return false;
    }
    if let Some(selector) = &options.module
        && !matches_module_selector(module, selector)
    {
        return false;
    }
    if let Some(profile) = options.abi
        && !module.abi_profiles.contains(&profile)
    {
        return false;
    }
    if let Some(matched) = interface_matched_modules
        && !matched.contains(&module.path)
    {
        return false;
    }
    true
}

/// Recursively filters a `ComponentNode`, returning all visible core module paths in its subtree.
fn filter_component_node(
    node: &mut ComponentNode,
    options: &FilterOptions,
    interface_matched_modules: Option<&BTreeSet<String>>,
    summary: &mut FilterSummary,
) -> BTreeSet<String> {
    let mut visible_paths = BTreeSet::new();

    // Determine which direct core modules survive.
    let mut kept_modules = Vec::with_capacity(node.core_modules.len());
    for module in &node.core_modules {
        if is_hidden_by_role(module, options, summary) {
            continue;
        }
        if let Some(selector) = &options.module
            && !matches_module_selector(module, selector)
        {
            continue;
        }
        if let Some(profile) = options.abi
            && !module.abi_profiles.contains(&profile)
        {
            continue;
        }
        if let Some(matched) = interface_matched_modules
            && !matched.contains(&module.path)
        {
            continue;
        }
        visible_paths.insert(module.path.clone());
        kept_modules.push(module.clone());
    }
    node.core_modules = kept_modules;

    // Recursively filter nested components and prune empty subtrees.
    let mut kept_nested = Vec::with_capacity(node.nested_components.len());
    for mut nested in std::mem::take(&mut node.nested_components) {
        let child_visible =
            filter_component_node(&mut nested, options, interface_matched_modules, summary);
        if !child_visible.is_empty() {
            visible_paths.extend(child_visible);
            kept_nested.push(nested);
        }
    }
    node.nested_components = kept_nested;

    // Keep component-level metadata consistent with visible modules.
    node.wiring.edges.retain(|edge| {
        visible_paths.contains(&edge.target_module_path)
            || match &edge.source {
                WiringSource::CoreModuleExport { module_path, .. } => {
                    options.module.is_some() && visible_paths.contains(module_path)
                }
                _ => false,
            }
    });

    node.canonical_ops.retain(|op| {
        op.associated_modules.is_empty()
            || op
                .associated_modules
                .iter()
                .any(|p| visible_paths.contains(p))
    });

    node.wit_mappings.retain(|m| {
        visible_paths.contains(&m.module_path)
            && options
                .interface
                .as_deref()
                .is_none_or(|q| m.interface.matches_query(q))
    });

    node.logical_wit_relations.retain(|rel| {
        visible_paths.contains(&rel.user_module_path)
            && options
                .interface
                .as_deref()
                .is_none_or(|q| WitInterfaceId::parse(&rel.interface_id).matches_query(q))
    });

    if let Some(query) = &options.interface {
        node.wit_interfaces
            .retain(|iface| iface.id.matches_query(query));
    }

    visible_paths
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_abi_core::{
        BoundaryScope, LogicalWitRelation, ModuleRoleInfo, ModuleWitInterface, WitDirection,
    };

    fn make_module(path: &str, index: u32, name: Option<&str>, role: ModuleRole) -> CoreModuleInfo {
        CoreModuleInfo {
            path: path.to_string(),
            index,
            name: name.map(ToString::to_string),
            role: Some(ModuleRoleInfo {
                role,
                adapter_subtype: None,
                evidence: Vec::new(),
            }),
            ..CoreModuleInfo::default()
        }
    }

    fn sample_component_report() -> AnalysisReport {
        let shim = make_module("module[0]", 0, Some("shim"), ModuleRole::Shim);
        let mut adapter = make_module("module[1]", 1, Some("p1_adapter"), ModuleRole::Adapter);
        adapter.wit_interfaces.push(ModuleWitInterface {
            id: WitInterfaceId::parse("wasi:cli/stdout@0.2.0"),
            direction: WitDirection::Import,
            scope: BoundaryScope::Host,
            items: vec!["get-stdout".to_string()],
            via_canonical_op: Some("lower".to_string()),
        });
        let user = make_module("module[2]", 2, Some("user_app"), ModuleRole::User);

        let mut nested_user = make_module(
            "component[0]/module[0]",
            0,
            Some("inner_worker"),
            ModuleRole::User,
        );
        nested_user.wit_interfaces.push(ModuleWitInterface {
            id: WitInterfaceId::parse("acme:demo/greeter"),
            direction: WitDirection::Export,
            scope: BoundaryScope::Host,
            items: vec!["greet".to_string()],
            via_canonical_op: Some("lift".to_string()),
        });

        let nested = ComponentNode {
            path: "component[0]".to_string(),
            index: 0,
            core_modules: vec![nested_user],
            ..ComponentNode::default()
        };

        let root = ComponentNode {
            path: "root".to_string(),
            core_modules: vec![shim, adapter, user],
            nested_components: vec![nested],
            logical_wit_relations: vec![LogicalWitRelation {
                user_module_path: "module[2]".to_string(),
                user_module_index: 2,
                direction: WitDirection::Import,
                interface_id: "wasi:cli/stdout@0.2.0".to_string(),
                item_name: Some("get-stdout".to_string()),
                via_modules: vec!["module[1]".to_string(), "module[0]".to_string()],
                via_roles: vec![ModuleRole::Adapter, ModuleRole::Shim],
                source_core_import: Some("wasi_snapshot_preview1::fd_write".to_string()),
            }],
            ..ComponentNode::default()
        };

        AnalysisReport::from_component(1024, root)
    }

    #[test]
    fn hide_shims_and_adapters_counts_hidden_modules() {
        let report = sample_component_report();
        let opts = FilterOptions {
            hide_shims: true,
            hide_adapters: true,
            ..FilterOptions::default()
        };
        let filtered = apply_filters(&report, &opts).expect("should match user modules");
        assert_eq!(filtered.summary.total_core_modules, 4);
        assert_eq!(filtered.summary.matched_core_modules, 2);
        assert_eq!(filtered.summary.hidden_shims, 1);
        assert_eq!(filtered.summary.hidden_adapters, 1);
        let paths: Vec<&str> = filtered
            .report
            .all_core_modules()
            .into_iter()
            .map(|m| m.path.as_str())
            .collect();
        assert_eq!(paths, vec!["module[2]", "component[0]/module[0]"]);
    }

    #[test]
    fn interface_filter_matches_logical_wit_relations_and_prunes_empty_nested() {
        let report = sample_component_report();
        let opts = FilterOptions {
            interface: Some("wasi:cli/stdout".to_string()),
            hide_adapters: true,
            hide_shims: true,
            ..FilterOptions::default()
        };
        let filtered = apply_filters(&report, &opts).expect("user_app traces to stdout");
        let root = filtered.report.root_component.as_ref().unwrap();
        assert!(root.nested_components.is_empty());
        assert_eq!(root.core_modules.len(), 1);
        assert_eq!(root.core_modules[0].path, "module[2]");
    }

    #[test]
    fn module_selector_matches_by_name_path_and_index() {
        let report = sample_component_report();

        let by_name = apply_filters(
            &report,
            &FilterOptions {
                module: Some("inner_worker".to_string()),
                ..FilterOptions::default()
            },
        )
        .expect("should match by name");
        assert_eq!(by_name.report.all_core_modules().len(), 1);
        assert_eq!(
            by_name.report.all_core_modules()[0].path,
            "component[0]/module[0]"
        );

        let by_path = apply_filters(
            &report,
            &FilterOptions {
                module: Some("module[1]".to_string()),
                ..FilterOptions::default()
            },
        )
        .expect("should match by path");
        assert_eq!(by_path.report.all_core_modules().len(), 1);
        assert_eq!(by_path.report.all_core_modules()[0].path, "module[1]");

        let by_index = apply_filters(
            &report,
            &FilterOptions {
                module: Some("2".to_string()),
                ..FilterOptions::default()
            },
        )
        .expect("should match by index");
        assert_eq!(by_index.report.all_core_modules().len(), 1);
        assert_eq!(by_index.report.all_core_modules()[0].path, "module[2]");
    }

    #[test]
    fn unmatched_filter_returns_error() {
        let report = sample_component_report();
        let err = apply_filters(
            &report,
            &FilterOptions {
                interface: Some("wasi:http/incoming-handler".to_string()),
                ..FilterOptions::default()
            },
        )
        .expect_err("should fail when nothing matches");
        assert!(err.to_string().contains("--interface"));
    }

    #[test]
    fn abi_filter_selects_matching_modules_prunes_unmatched_diagnostics_and_errors_on_no_match() {
        use wasm_abi_core::Diagnostic;

        let mut report = sample_component_report();
        for m in report.all_core_modules_mut() {
            match m.path.as_str() {
                "module[1]" => m.abi_profiles = vec![AbiProfile::WasiPreview1],
                "module[2]" => {
                    m.abi_profiles = vec![AbiProfile::WasiPreview1, AbiProfile::CanonicalAbi]
                }
                _ => m.abi_profiles = vec![AbiProfile::CustomCore],
            }
        }
        report.diagnostics = vec![
            Diagnostic {
                code: "ABI001".to_string(),
                severity: DiagnosticSeverity::Error,
                scope: "module[2]".to_string(),
                message: "bad realloc".to_string(),
                evidence: Vec::new(),
            },
            Diagnostic {
                code: "FEAT001".to_string(),
                severity: DiagnosticSeverity::Error,
                scope: "component[0]/module[0]".to_string(),
                message: "disallowed feature".to_string(),
                evidence: Vec::new(),
            },
            Diagnostic {
                code: "WASI001".to_string(),
                severity: DiagnosticSeverity::Warning,
                scope: "root".to_string(),
                message: "version skew".to_string(),
                evidence: Vec::new(),
            },
        ];
        report.recompute_summary();

        let filtered = apply_filters(
            &report,
            &FilterOptions {
                abi: Some(AbiProfile::WasiPreview1),
                ..FilterOptions::default()
            },
        )
        .expect("should match preview1 modules");
        assert_eq!(filtered.summary.abi, Some(AbiProfile::WasiPreview1));
        assert_eq!(filtered.summary.matched_core_modules, 2);
        let paths: Vec<&str> = filtered
            .report
            .all_core_modules()
            .into_iter()
            .map(|m| m.path.as_str())
            .collect();
        assert_eq!(paths, vec!["module[1]", "module[2]"]);
        // Diagnostic on pruned module `component[0]/module[0]` is dropped; `module[2]` and `root` stay.
        let diag_codes: Vec<&str> = filtered
            .report
            .diagnostics
            .iter()
            .map(|d| d.code.as_str())
            .collect();
        assert_eq!(diag_codes, vec!["ABI001", "WASI001"]);
        assert_eq!(filtered.report.summary.diagnostic_count, 2);
        assert_eq!(filtered.report.summary.error_count, 1);
        assert_eq!(filtered.report.summary.warning_count, 1);

        let err = apply_filters(
            &report,
            &FilterOptions {
                abi: Some(AbiProfile::Emscripten),
                ..FilterOptions::default()
            },
        )
        .expect_err("no emscripten modules should return no-match error");
        assert!(err.to_string().contains("--abi 'emscripten'"));
    }

    #[test]
    fn only_warnings_filters_info_and_recomputes_diagnostic_counts() {
        use wasm_abi_core::Diagnostic;

        let mut report = sample_component_report();
        report.diagnostics = vec![
            Diagnostic {
                code: "ABI001".to_string(),
                severity: DiagnosticSeverity::Error,
                scope: "module[2]".to_string(),
                message: "error item".to_string(),
                evidence: Vec::new(),
            },
            Diagnostic {
                code: "ABI002".to_string(),
                severity: DiagnosticSeverity::Warning,
                scope: "root".to_string(),
                message: "warning item".to_string(),
                evidence: Vec::new(),
            },
            Diagnostic {
                code: "INFO001".to_string(),
                severity: DiagnosticSeverity::Info,
                scope: "root".to_string(),
                message: "info item".to_string(),
                evidence: Vec::new(),
            },
        ];
        report.recompute_summary();

        let filtered = apply_filters(
            &report,
            &FilterOptions {
                only_warnings: true,
                ..FilterOptions::default()
            },
        )
        .expect("only-warnings should succeed");
        assert!(filtered.active);
        assert!(filtered.summary.only_warnings);
        assert_eq!(filtered.summary.total_diagnostics, 3);
        assert_eq!(filtered.summary.matched_diagnostics, 2);
        assert_eq!(filtered.summary.hidden_info_diagnostics, 1);
        assert_eq!(filtered.report.summary.diagnostic_count, 2);
        assert_eq!(filtered.report.summary.error_count, 1);
        assert_eq!(filtered.report.summary.warning_count, 1);
        assert_eq!(filtered.report.summary.info_count, 0);
        assert!(
            filtered
                .report
                .diagnostics
                .iter()
                .all(|d| d.severity != DiagnosticSeverity::Info)
        );
    }
}
