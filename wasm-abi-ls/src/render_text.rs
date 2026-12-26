use std::fmt::Write;

use wasm_abi_core::{
    AdapterSubtype, BoundaryScope, CanonicalOpInfo, CanonicalOptions, ComponentInstanceKind,
    ComponentNode, CoreEntityRef, CoreInstanceKind, CoreModuleInfo, Diagnostic, DiagnosticSeverity,
    EvidenceConfidence, LifecycleProfile, LogicalWitRelation, LowLevelAbiProfile, MemoryEntry,
    MemoryOrigin, ModuleRoleInfo, ProducersField, ReportSummary, SectionInfo, TargetFeature,
    WiringGraph, WiringSource, WitInterfaceInfo,
};

use crate::filter::{FilterSummary, FilteredReport};

/// Options controlling text output rendering.
#[derive(Debug, Clone, Copy, Default)]
pub struct TextRenderOptions {
    pub verbose: bool,
    pub wiring: bool,
    pub color: bool,
    pub diagnostics_only: bool,
    pub section_summary: bool,
}

#[derive(Debug, Clone, Copy)]
struct Style {
    enabled: bool,
}

impl Style {
    fn new(enabled: bool) -> Self {
        Self { enabled }
    }

    fn paint(&self, code: &str, text: &str) -> String {
        if self.enabled {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }

    fn bold(&self, text: &str) -> String {
        self.paint("1", text)
    }

    fn dim(&self, text: &str) -> String {
        self.paint("2", text)
    }

    fn red(&self, text: &str) -> String {
        self.paint("31", text)
    }

    fn cyan(&self, text: &str) -> String {
        self.paint("36", text)
    }

    fn green(&self, text: &str) -> String {
        self.paint("32", text)
    }

    fn yellow(&self, text: &str) -> String {
        self.paint("33", text)
    }

    fn magenta(&self, text: &str) -> String {
        self.paint("35", text)
    }

    fn blue(&self, text: &str) -> String {
        self.paint("34", text)
    }
}

/// Renders the analysis report into a deterministic, human-readable hierarchical text tree
/// (or a diagnostic-focused summary when `opts.diagnostics_only` is enabled).
pub fn render_text(filtered: &FilteredReport, opts: TextRenderOptions) -> String {
    let mut out = String::new();
    let style = Style::new(opts.color);
    let report = &filtered.report;

    if let Some(module) = &report.core_module {
        let mut header = format!("{} ({} bytes)", style.bold("Core Module"), report.file_size);
        let flags = format_summary_flags(&report.summary);
        if !flags.is_empty() {
            let _ = write!(header, " {}", style.yellow(&flags));
        }
        append_diagnostic_badge(&mut header, &report.summary, &style);
        let _ = writeln!(out, "{header}");
        render_filter_note(&mut out, filtered, &style);
        if opts.diagnostics_only {
            render_diagnostics_section(
                &mut out,
                &report.diagnostics,
                &report.summary,
                true,
                &style,
            );
        } else {
            render_core_module(&mut out, module, "", true, opts, &style);
            if !report.diagnostics.is_empty() {
                let _ = writeln!(out);
                render_diagnostics_section(
                    &mut out,
                    &report.diagnostics,
                    &report.summary,
                    false,
                    &style,
                );
            }
        }
    } else if let Some(root) = &report.root_component {
        let mod_word = plural(
            report.summary.core_module_count,
            "core module",
            "core modules",
        );
        let mut details = vec![
            format!("{} bytes", report.file_size),
            format!("{} {mod_word}", report.summary.core_module_count),
        ];
        if report.summary.nested_component_count > 0 {
            let comp_word = plural(
                report.summary.nested_component_count,
                "nested component",
                "nested components",
            );
            details.push(format!(
                "{} {comp_word}",
                report.summary.nested_component_count
            ));
        }
        let mut header = format!("{} ({})", style.bold("Component"), details.join(", "));
        let flags = format_summary_flags(&report.summary);
        if !flags.is_empty() {
            let _ = write!(header, " {}", style.yellow(&flags));
        }
        append_diagnostic_badge(&mut header, &report.summary, &style);
        let _ = writeln!(out, "{header}");
        render_filter_note(&mut out, filtered, &style);
        if opts.diagnostics_only {
            render_diagnostics_section(
                &mut out,
                &report.diagnostics,
                &report.summary,
                true,
                &style,
            );
        } else {
            render_component_node(&mut out, root, "", true, true, opts, &style);
            if !report.diagnostics.is_empty() {
                let _ = writeln!(out);
                render_diagnostics_section(
                    &mut out,
                    &report.diagnostics,
                    &report.summary,
                    false,
                    &style,
                );
            }
        }
    }

    out
}

fn render_filter_note(out: &mut String, filtered: &FilteredReport, style: &Style) {
    if !filtered.active {
        return;
    }
    let summary: &FilterSummary = &filtered.summary;
    let mut parts = Vec::new();
    if summary.hidden_shims > 0 {
        parts.push(format!(
            "hidden {} {}",
            summary.hidden_shims,
            plural(summary.hidden_shims, "shim", "shims")
        ));
    }
    if summary.hidden_adapters > 0 {
        parts.push(format!(
            "hidden {} {}",
            summary.hidden_adapters,
            plural(summary.hidden_adapters, "adapter", "adapters")
        ));
    }
    if let Some(m) = &summary.module {
        parts.push(format!("module={m}"));
    }
    if let Some(i) = &summary.interface {
        parts.push(format!("interface={i}"));
    }
    if let Some(abi) = summary.abi {
        parts.push(format!("abi={abi}"));
    }
    if summary.only_warnings {
        if summary.hidden_info_diagnostics > 0 {
            parts.push(format!(
                "only-warnings (hidden {} info)",
                summary.hidden_info_diagnostics
            ));
        } else {
            parts.push("only-warnings".to_string());
        }
    }
    parts.push(format!(
        "showing {} of {} core modules",
        summary.matched_core_modules, summary.total_core_modules
    ));
    let _ = writeln!(out, "{} {}", style.dim("Filter:"), parts.join(", "));
}

fn append_diagnostic_badge(header: &mut String, summary: &ReportSummary, style: &Style) {
    if summary.diagnostic_count == 0 {
        return;
    }
    let counts = format_diagnostic_counts(summary);
    let badge = format!("[{counts}]");
    let painted = if summary.error_count > 0 {
        style.red(&badge)
    } else if summary.warning_count > 0 {
        style.yellow(&badge)
    } else {
        style.cyan(&badge)
    };
    let _ = write!(header, " {painted}");
}

fn format_diagnostic_counts(summary: &ReportSummary) -> String {
    let mut parts = Vec::new();
    if summary.error_count > 0 {
        parts.push(format!(
            "{} {}",
            summary.error_count,
            plural(summary.error_count, "error", "errors")
        ));
    }
    if summary.warning_count > 0 {
        parts.push(format!(
            "{} {}",
            summary.warning_count,
            plural(summary.warning_count, "warning", "warnings")
        ));
    }
    if summary.info_count > 0 {
        parts.push(format!("{} info", summary.info_count));
    }
    parts.join(", ")
}

fn render_diagnostics_section(
    out: &mut String,
    diagnostics: &[Diagnostic],
    summary: &ReportSummary,
    show_when_empty: bool,
    style: &Style,
) {
    if diagnostics.is_empty() {
        if show_when_empty {
            let _ = writeln!(out, "{} none", style.bold("Diagnostics:"));
        }
        return;
    }

    let counts = format_diagnostic_counts(summary);
    let _ = writeln!(
        out,
        "{} ({}: {counts}):",
        style.bold("Diagnostics"),
        diagnostics.len()
    );
    for diag in diagnostics {
        let severity_badge = match diag.severity {
            DiagnosticSeverity::Error => style.red("[error]"),
            DiagnosticSeverity::Warning => style.yellow("[warning]"),
            DiagnosticSeverity::Info => style.cyan("[info]"),
        };
        let code = style.bold(&diag.code);
        let scope = style.dim(&format!("({})", diag.scope));
        let _ = writeln!(out, "  - {severity_badge} {code} {scope}: {}", diag.message);
        for ev in &diag.evidence {
            let _ = writeln!(out, "      {} {ev}", style.dim("evidence:"));
        }
    }
}

fn format_summary_flags(summary: &wasm_abi_core::ReportSummary) -> String {
    let mut flags = Vec::new();
    if summary.has_multi_instantiation {
        flags.push("multi-instantiation");
    }
    if summary.has_memory64 {
        flags.push("memory64");
    }
    if summary.has_shared_memory {
        flags.push("shared-memory");
    }
    if summary.has_multi_memory {
        flags.push("multi-memory");
    }
    if flags.is_empty() {
        String::new()
    } else {
        format!("[{}]", flags.join(", "))
    }
}

fn render_component_node(
    out: &mut String,
    node: &ComponentNode,
    prefix: &str,
    is_last: bool,
    is_root: bool,
    opts: TextRenderOptions,
    style: &Style,
) {
    let (branch, child_prefix) = if is_root {
        ("", String::new())
    } else if is_last {
        ("└── ", format!("{prefix}    "))
    } else {
        ("├── ", format!("{prefix}│   "))
    };

    let label = style.cyan(&node.path);
    let mut meta = vec![format!("{} bytes", node.byte_size)];
    if !node.imports.is_empty() {
        meta.push(format!(
            "{} {}",
            node.imports.len(),
            plural(node.imports.len(), "import", "imports")
        ));
    }
    if !node.exports.is_empty() {
        meta.push(format!(
            "{} {}",
            node.exports.len(),
            plural(node.exports.len(), "export", "exports")
        ));
    }
    if node.wiring.has_multi_instantiation {
        meta.push("multi-instantiation".to_string());
    }
    let _ = writeln!(
        out,
        "{prefix}{branch}{label} {}",
        style.dim(&format!("({})", meta.join(", ")))
    );

    let has_children = !node.core_modules.is_empty() || !node.nested_components.is_empty();
    let detail_prefix = if has_children {
        format!("{child_prefix}│ ")
    } else {
        format!("{child_prefix}  ")
    };

    if !node.producers.is_empty() {
        render_producers(out, &node.producers, &detail_prefix, style);
    }

    if !node.declared_target_features.is_empty() {
        render_declared_target_features(out, &node.declared_target_features, &detail_prefix, style);
    }

    if !node.wit_interfaces.is_empty() {
        render_component_wit_interfaces(out, &node.wit_interfaces, &detail_prefix, opts, style);
    }

    if !node.logical_wit_relations.is_empty() {
        render_logical_wit_relations(out, &node.logical_wit_relations, &detail_prefix, style);
    }

    if !node.canonical_ops.is_empty() {
        let any_module_has_ops = node
            .core_modules
            .iter()
            .any(|m| !m.canonical_ops.is_empty());
        if opts.verbose || !any_module_has_ops {
            let _ = writeln!(
                out,
                "{detail_prefix}{} ({}):",
                style.bold("Canonical ops"),
                node.canonical_ops.len()
            );
            for op in &node.canonical_ops {
                let _ = writeln!(out, "{detail_prefix}  - {}", format_canonical_op(op));
            }
        }
    }

    if opts.verbose && (!node.imports.is_empty() || !node.exports.is_empty()) {
        if !node.imports.is_empty() {
            let _ = writeln!(
                out,
                "{detail_prefix}{} ({}):",
                style.bold("Component imports"),
                node.imports.len()
            );
            for imp in &node.imports {
                let mut line = format!("{detail_prefix}  - {:?} {}", imp.kind, imp.name);
                if let Some(summary) = &imp.type_summary {
                    let _ = write!(line, " : {summary}");
                }
                let _ = writeln!(out, "{line}");
            }
        }
        if !node.exports.is_empty() {
            let _ = writeln!(
                out,
                "{detail_prefix}{} ({}):",
                style.bold("Component exports"),
                node.exports.len()
            );
            for exp in &node.exports {
                let mut line = format!("{detail_prefix}  - {:?} {}", exp.kind, exp.name);
                if let Some(src) = &exp.source_module_path {
                    let _ = write!(line, " (from {src})");
                }
                let _ = writeln!(out, "{line}");
            }
        }
    }

    if opts.wiring {
        render_wiring(out, &node.wiring, &detail_prefix, style);
    }

    if (opts.section_summary || opts.verbose) && !node.sections.is_empty() {
        render_section_summary(out, &node.sections, &detail_prefix, style);
    }

    let total_children = node.core_modules.len() + node.nested_components.len();
    for (idx, module) in node.core_modules.iter().enumerate() {
        let child_is_last = idx + 1 == total_children;
        render_core_module(out, module, &child_prefix, child_is_last, opts, style);
    }

    for (idx, nested) in node.nested_components.iter().enumerate() {
        let child_is_last = node.core_modules.len() + idx + 1 == total_children;
        render_component_node(
            out,
            nested,
            &child_prefix,
            child_is_last,
            false,
            opts,
            style,
        );
    }
}

fn render_component_wit_interfaces(
    out: &mut String,
    interfaces: &[WitInterfaceInfo],
    prefix: &str,
    opts: TextRenderOptions,
    style: &Style,
) {
    let _ = writeln!(
        out,
        "{prefix}{} ({}):",
        style.bold("WIT interfaces"),
        interfaces.len()
    );
    for iface in interfaces {
        let scope_tag = format_scope(iface.scope, style);
        let dir = style.blue(iface.direction.as_str());
        let _ = writeln!(out, "{prefix}  - {dir} {scope_tag} {}", iface.id);
        if opts.verbose && !iface.items.is_empty() {
            for item in &iface.items {
                let mut line = format!("{prefix}      {} {}", item.kind_label(), item.name);
                if let Some(sig) = &item.signature {
                    let _ = write!(line, ": {sig}");
                }
                let _ = writeln!(out, "{line}");
            }
        }
    }
}

trait WitItemKindLabel {
    fn kind_label(&self) -> &'static str;
}

impl WitItemKindLabel for wasm_abi_core::WitItem {
    fn kind_label(&self) -> &'static str {
        match self.kind {
            wasm_abi_core::WitItemKind::Func => "func",
            wasm_abi_core::WitItemKind::Resource => "resource",
            wasm_abi_core::WitItemKind::Constructor => "constructor",
            wasm_abi_core::WitItemKind::Method => "method",
            wasm_abi_core::WitItemKind::Static => "static",
            wasm_abi_core::WitItemKind::Type => "type",
        }
    }
}

fn render_logical_wit_relations(
    out: &mut String,
    relations: &[LogicalWitRelation],
    prefix: &str,
    style: &Style,
) {
    let _ = writeln!(
        out,
        "{prefix}{} ({}):",
        style.bold("Logical WIT relations"),
        relations.len()
    );
    for rel in relations {
        let mut via_parts = Vec::new();
        for (idx, mod_path) in rel.via_modules.iter().enumerate() {
            if let Some(role) = rel.via_roles.get(idx) {
                via_parts.push(format!("{role} {mod_path}"));
            } else {
                via_parts.push(mod_path.clone());
            }
        }
        let via = if via_parts.is_empty() {
            "direct".to_string()
        } else {
            format!("via {}", via_parts.join(" -> "))
        };
        let mut line = format!(
            "{prefix}  - {} --({via})--> {} {}",
            rel.user_module_path, rel.direction, rel.interface_id
        );
        if let Some(item) = &rel.item_name {
            let _ = write!(line, "#{item}");
        }
        if let Some(src) = &rel.source_core_import {
            let _ = write!(line, " [from {src}]");
        }
        let _ = writeln!(out, "{line}");
    }
}

fn render_wiring(out: &mut String, wiring: &WiringGraph, prefix: &str, style: &Style) {
    if wiring.core_instances.is_empty()
        && wiring.component_instances.is_empty()
        && wiring.edges.is_empty()
    {
        return;
    }

    let _ = writeln!(out, "{prefix}{}:", style.bold("Wiring"));

    if !wiring.core_instances.is_empty() {
        for inst in &wiring.core_instances {
            match &inst.kind {
                CoreInstanceKind::Instantiate {
                    module_index,
                    module_path,
                } => {
                    let multi = wiring
                        .module_instantiation_counts
                        .get(module_index)
                        .copied()
                        .unwrap_or(1);
                    let suffix = if multi > 1 {
                        format!(" ({multi}x instantiated)")
                    } else {
                        String::new()
                    };
                    let _ = writeln!(
                        out,
                        "{prefix}  instance {} = instantiate {module_path}{suffix}",
                        style.cyan(&inst.id)
                    );
                }
                CoreInstanceKind::FromExports { export_count } => {
                    let _ = writeln!(
                        out,
                        "{prefix}  instance {} = synthetic ({export_count} {})",
                        style.dim(&inst.id),
                        plural(*export_count, "export", "exports")
                    );
                }
            }
        }
    }

    if !wiring.component_instances.is_empty() {
        for inst in &wiring.component_instances {
            match &inst.kind {
                ComponentInstanceKind::Instantiate {
                    component_index,
                    component_path,
                } => {
                    let target = component_path
                        .clone()
                        .unwrap_or_else(|| format!("component[{component_index}]"));
                    let _ = writeln!(
                        out,
                        "{prefix}  comp-instance {} = instantiate {target}",
                        style.cyan(&inst.id)
                    );
                }
                ComponentInstanceKind::FromExports { export_count } => {
                    let _ = writeln!(
                        out,
                        "{prefix}  comp-instance {} = synthetic ({export_count} {})",
                        style.dim(&inst.id),
                        plural(*export_count, "export", "exports")
                    );
                }
                ComponentInstanceKind::Imported { import_name } => {
                    let _ = writeln!(
                        out,
                        "{prefix}  comp-instance {} = import {import_name}",
                        style.blue(&inst.id)
                    );
                }
            }
        }
    }

    for edge in &wiring.edges {
        let target_import = match &edge.import_name {
            Some(name) => format!("{}::{name}", edge.import_module),
            None => edge.import_module.clone(),
        };
        let _ = writeln!(
            out,
            "{prefix}  {} ({}) import {target_import} <- {}",
            edge.target_instance_id,
            edge.target_module_path,
            format_wiring_source(&edge.source)
        );
    }
}

fn format_wiring_source(source: &WiringSource) -> String {
    match source {
        WiringSource::CoreModuleExport {
            instance_id,
            module_path,
            export_name,
            ..
        } => format!("core-export {instance_id} ({module_path})::{export_name}"),
        WiringSource::CanonicalOp {
            canonical_index,
            op_name,
            target_interface,
            target_item,
        } => {
            let mut s = format!("canon[{canonical_index}] {op_name}");
            if let Some(iface) = target_interface {
                let _ = write!(s, " {iface}");
                if let Some(item) = target_item {
                    let _ = write!(s, "#{item}");
                }
            } else if let Some(item) = target_item {
                let _ = write!(s, " {item}");
            }
            s
        }
        WiringSource::ComponentImport {
            import_name,
            item_name,
        } => match item_name {
            Some(item) => format!("component-import {import_name}#{item}"),
            None => format!("component-import {import_name}"),
        },
        WiringSource::ComponentInstanceExport {
            instance_id,
            export_name,
            source_component_path,
        } => match source_component_path {
            Some(path) => format!("comp-export {instance_id} ({path})::{export_name}"),
            None => format!("comp-export {instance_id}::{export_name}"),
        },
        WiringSource::SyntheticInstance {
            instance_id,
            export_name,
        } => format!("synthetic {instance_id}::{export_name}"),
        WiringSource::Unknown { detail } => format!("unknown ({detail})"),
    }
}

fn render_core_module(
    out: &mut String,
    module: &CoreModuleInfo,
    prefix: &str,
    is_last: bool,
    opts: TextRenderOptions,
    style: &Style,
) {
    let (branch, body_prefix) = if prefix.is_empty() && is_last {
        ("└── ", "    ".to_string())
    } else if is_last {
        ("└── ", format!("{prefix}    "))
    } else {
        ("├── ", format!("{prefix}│   "))
    };

    let mut title = style.green(&module.path);
    if let Some(name) = &module.name {
        let _ = write!(title, " {}", style.bold(&format!("\"{name}\"")));
    }
    let _ = write!(
        title,
        " {}",
        style.dim(&format!("({} bytes)", module.byte_size))
    );
    if let Some(role) = &module.role {
        let _ = write!(title, " {}", style.magenta(&format_role_tag(role)));
    }
    let _ = writeln!(out, "{prefix}{branch}{title}");

    // ABI profile + execution model + memory features
    let profiles = if module.abi_profiles.is_empty() {
        "unknown".to_string()
    } else {
        module
            .abi_profiles
            .iter()
            .map(|p| p.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut abi_line = format!("{} {profiles}", style.dim("ABI:"));
    if !module.execution_models.is_empty() {
        let models = module
            .execution_models
            .iter()
            .map(|m| m.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let _ = write!(abi_line, "  {} {models}", style.dim("exec:"));
    }
    let mut mem_flags = Vec::new();
    if module.has_memory64 {
        mem_flags.push("memory64");
    }
    if module.has_shared_memory {
        mem_flags.push("shared-memory");
    }
    if module.has_multi_memory {
        mem_flags.push("multi-memory");
    }
    if !mem_flags.is_empty() {
        let _ = write!(
            abi_line,
            "  {}",
            style.yellow(&format!("[{}]", mem_flags.join(", ")))
        );
    }
    let _ = writeln!(out, "{body_prefix}{abi_line}");

    // Counts line
    let mut counts = vec![
        format!(
            "{} {}",
            module.imports.len(),
            plural(module.imports.len(), "import", "imports")
        ),
        format!(
            "{} {}",
            module.exports.len(),
            plural(module.exports.len(), "export", "exports")
        ),
        format!(
            "{} {}",
            module.sections.len(),
            plural(module.sections.len(), "section", "sections")
        ),
    ];
    if module.has_rec_group {
        counts.push("rec-group".to_string());
    }
    if module.has_name_section {
        counts.push("name-section".to_string());
    }
    let _ = writeln!(
        out,
        "{body_prefix}{} {}",
        style.dim("Summary:"),
        counts.join(", ")
    );

    // Producers metadata
    if !module.producers.is_empty() {
        render_producers(out, &module.producers, &body_prefix, style);
    }

    // Declared target_features vs observed features (strictly separate lines)
    if !module.declared_target_features.is_empty() {
        render_declared_target_features(out, &module.declared_target_features, &body_prefix, style);
    } else if !module.observed_features.is_empty() {
        let _ = writeln!(out, "{body_prefix}{} none", style.dim("Target features:"));
    }
    if !module.observed_features.is_empty() {
        let _ = writeln!(
            out,
            "{body_prefix}{} {}",
            style.dim("Observed features:"),
            module.observed_features.join(", ")
        );
    }

    // Low-level ABI summary/details (linear memory, stack/allocator symbols, lifecycle)
    render_low_level_abi(out, &module.low_level_abi, &body_prefix, opts, style);

    // Associated WIT interfaces
    if !module.wit_interfaces.is_empty() {
        let _ = writeln!(out, "{body_prefix}{}:", style.dim("WIT"));
        for iface in &module.wit_interfaces {
            let scope_tag = format_scope(iface.scope, style);
            let dir = style.blue(iface.direction.as_str());
            let mut line = format!("{body_prefix}  - {dir} {scope_tag} {}", iface.id);
            if let Some(op) = &iface.via_canonical_op {
                let _ = write!(line, " (via {op})");
            }
            if !iface.items.is_empty() {
                let _ = write!(line, " [{}]", iface.items.join(", "));
            }
            let _ = writeln!(out, "{line}");
        }
    }

    // Per-module Canonical ABI operations
    if !module.canonical_ops.is_empty() {
        let _ = writeln!(out, "{body_prefix}{}:", style.dim("Canonical ABI"));
        for op in &module.canonical_ops {
            let _ = writeln!(out, "{body_prefix}  - {}", format_canonical_op(op));
        }
    }

    if opts.verbose {
        render_core_module_verbose(out, module, &body_prefix, style);
    }

    if (opts.section_summary || opts.verbose) && !module.sections.is_empty() {
        render_section_summary(out, &module.sections, &body_prefix, style);
    }
}

fn render_producers(out: &mut String, producers: &[ProducersField], prefix: &str, style: &Style) {
    let _ = writeln!(out, "{prefix}{}:", style.dim("Producers"));
    for field in producers {
        let entries = field
            .entries
            .iter()
            .map(|e| {
                if e.version.is_empty() {
                    e.name.clone()
                } else {
                    format!("{}={}", e.name, e.version)
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "{prefix}  - {}: {entries}", field.field);
    }
}

fn render_declared_target_features(
    out: &mut String,
    features: &[TargetFeature],
    prefix: &str,
    style: &Style,
) {
    let list = features
        .iter()
        .map(TargetFeature::formatted)
        .collect::<Vec<_>>()
        .join(", ");
    let _ = writeln!(out, "{prefix}{} {list}", style.dim("Target features:"));
}

fn render_low_level_abi(
    out: &mut String,
    ll: &LowLevelAbiProfile,
    prefix: &str,
    opts: TextRenderOptions,
    style: &Style,
) {
    if ll.memory.count == 1 {
        let entry = &ll.memory.memories[0];
        let _ = writeln!(
            out,
            "{prefix}{} {}",
            style.dim("Memory (1):"),
            format_memory_entry(entry)
        );
    } else if ll.memory.count > 1 {
        let _ = writeln!(
            out,
            "{prefix}{} ({}):",
            style.dim("Memory"),
            ll.memory.count
        );
        for entry in &ll.memory.memories {
            let _ = writeln!(out, "{prefix}  - {}", format_memory_entry(entry));
        }
    }

    if !ll.stack_allocator.symbols.is_empty() {
        if opts.verbose {
            let _ = writeln!(
                out,
                "{prefix}{} ({}):",
                style.dim("Low-level symbols"),
                ll.stack_allocator.symbols.len()
            );
            for sym in &ll.stack_allocator.symbols {
                let qname = match &sym.module {
                    Some(m) => format!("{m}::{}", sym.name),
                    None => sym.name.clone(),
                };
                let _ = writeln!(
                    out,
                    "{prefix}  - [{}] {} {} {qname} : {}",
                    sym.category, sym.direction, sym.kind, sym.signature_display
                );
            }
        } else {
            let names = ll.all_symbol_names().join(", ");
            let _ = writeln!(out, "{prefix}{} {names}", style.dim("Low-level symbols:"));
        }
    }

    let lifecycle_items = format_lifecycle_indicators(&ll.lifecycle);
    if !lifecycle_items.is_empty() {
        let _ = writeln!(
            out,
            "{prefix}{} {}",
            style.dim("Lifecycle:"),
            lifecycle_items.join(", ")
        );
    }
}

fn format_memory_entry(entry: &MemoryEntry) -> String {
    let kind = if entry.signature.memory64 {
        "memory64"
    } else {
        "memory32"
    };
    let mut spec = vec![kind.to_string()];
    if entry.signature.shared {
        spec.push("shared".to_string());
    }
    let limits = match entry.signature.maximum {
        Some(max) => format!("{}..{max}", entry.signature.initial),
        None => format!("{}..", entry.signature.initial),
    };
    spec.push(limits);
    if let Some(page_log2) = entry.signature.page_size_log2 {
        spec.push(format!("page=2^{page_log2}"));
    }

    let mut provenance = Vec::new();
    match entry.origin {
        MemoryOrigin::Imported => {
            if let (Some(m), Some(n)) = (&entry.import_module, &entry.import_name) {
                provenance.push(format!("imported {m}::{n}"));
            } else {
                provenance.push("imported".to_string());
            }
        }
        MemoryOrigin::Defined => provenance.push("defined".to_string()),
    }
    if !entry.exported_names.is_empty() {
        provenance.push(format!("export: {}", entry.exported_names.join(", ")));
    }

    format!(
        "mem[{}] {} ({})",
        entry.index,
        spec.join(" "),
        provenance.join(", ")
    )
}

fn format_lifecycle_indicators(lc: &LifecycleProfile) -> Vec<String> {
    let mut items = Vec::new();
    if lc.has_command_entry {
        items.push("_start".to_string());
    }
    if lc.has_reactor_init {
        items.push("_initialize".to_string());
    }
    if lc.has_start_section {
        match lc.start_function {
            Some(idx) => items.push(format!("start(func[{idx}])")),
            None => items.push("start-section".to_string()),
        }
    }
    if lc.has_ctors {
        items.push("__wasm_call_ctors".to_string());
    }
    if lc.has_dtors {
        items.push("__wasm_call_dtors".to_string());
    }
    if lc.has_thread_start {
        items.push("wasi_thread_start".to_string());
    }
    if lc.has_indirect_function_table {
        if let Some(tbl) = &lc.indirect_table {
            let limits = match tbl.maximum {
                Some(max) => format!("{}..{max}", tbl.initial),
                None => format!("{}..", tbl.initial),
            };
            items.push(format!("indirect-table ({limits} {})", tbl.element_type));
        } else {
            items.push("indirect-table".to_string());
        }
    }
    items
}

fn render_section_summary(out: &mut String, sections: &[SectionInfo], prefix: &str, style: &Style) {
    let total_bytes: usize = sections.iter().map(|s| s.byte_size).sum();
    let _ = writeln!(
        out,
        "{prefix}{} ({} {}, {} bytes total):",
        style.dim("Section summary"),
        sections.len(),
        plural(sections.len(), "section", "sections"),
        total_bytes
    );
    for sec in sections {
        let _ = writeln!(out, "{prefix}  - {}: {} bytes", sec.name, sec.byte_size);
    }
}

fn render_core_module_verbose(
    out: &mut String,
    module: &CoreModuleInfo,
    prefix: &str,
    style: &Style,
) {
    if let Some(role) = &module.role
        && !role.evidence.is_empty()
    {
        let _ = writeln!(out, "{prefix}{}:", style.dim("Role evidence"));
        for ev in &role.evidence {
            let conf = match ev.confidence {
                EvidenceConfidence::Deterministic => "deterministic",
                EvidenceConfidence::Heuristic => "heuristic",
            };
            let _ = writeln!(out, "{prefix}  - [{conf}] {}: {}", ev.signal, ev.detail);
        }
    }

    if !module.abi_evidence.is_empty() {
        let _ = writeln!(out, "{prefix}{}:", style.dim("ABI evidence"));
        for ev in &module.abi_evidence {
            let _ = writeln!(
                out,
                "{prefix}  - [{}] {} ({})",
                ev.profile, ev.symbol, ev.reason
            );
        }
    }

    if !module.imports.is_empty() {
        let _ = writeln!(
            out,
            "{prefix}{} ({}):",
            style.dim("Imports"),
            module.imports.len()
        );
        for imp in &module.imports {
            let _ = writeln!(
                out,
                "{prefix}  - {} {} : {}",
                imp.kind,
                imp.qualified_name(),
                imp.signature.format_signature()
            );
        }
    }

    if !module.exports.is_empty() {
        let _ = writeln!(
            out,
            "{prefix}{} ({}):",
            style.dim("Exports"),
            module.exports.len()
        );
        for exp in &module.exports {
            let sig = exp
                .signature
                .as_ref()
                .map_or_else(|| "unknown".to_string(), |s| s.format_signature());
            let _ = writeln!(out, "{prefix}  - {} {} : {sig}", exp.kind, exp.name);
        }
    }
}

fn format_role_tag(role: &ModuleRoleInfo) -> String {
    match role.adapter_subtype {
        Some(subtype) if subtype != AdapterSubtype::Unknown => {
            format!("[role: {} ({subtype})]", role.role)
        }
        _ => format!("[role: {}]", role.role),
    }
}

fn format_scope(scope: BoundaryScope, style: &Style) -> String {
    match scope {
        BoundaryScope::Host => style.green("[host]"),
        BoundaryScope::Internal => style.yellow("[internal]"),
    }
}

fn format_canonical_op(op: &CanonicalOpInfo) -> String {
    let mut parts = Vec::new();
    if let Some(func) = &op.core_func {
        parts.push(format!("func={}", format_entity_ref(func)));
    }
    if let Some(idx) = op.component_func_index {
        parts.push(format!("component-func={idx}"));
    }
    if let Some(idx) = op.resource_type_index {
        parts.push(format!("resource-type={idx}"));
    }
    format_canonical_options(&op.options, op.is_async, &mut parts);
    if parts.is_empty() {
        op.op.clone()
    } else {
        format!("{} ({})", op.op, parts.join(", "))
    }
}

fn format_canonical_options(opts: &CanonicalOptions, op_is_async: bool, parts: &mut Vec<String>) {
    if let Some(enc) = opts.string_encoding {
        parts.push(format!("encoding={enc}"));
    }
    if let Some(mem) = &opts.memory {
        parts.push(format!("memory={}", format_entity_ref(mem)));
    }
    if let Some(realloc) = &opts.realloc {
        parts.push(format!("realloc={}", format_entity_ref(realloc)));
    }
    if let Some(post_return) = &opts.post_return {
        parts.push(format!("post-return={}", format_entity_ref(post_return)));
    }
    if opts.is_async || op_is_async {
        parts.push("async".to_string());
    }
    if let Some(cb) = &opts.callback {
        parts.push(format!("callback={}", format_entity_ref(cb)));
    }
    if opts.gc {
        parts.push("gc".to_string());
    }
}

fn format_entity_ref(entity: &CoreEntityRef) -> String {
    match (&entity.module_path, &entity.export_name) {
        (Some(path), Some(name)) => format!("{path}::{name}"),
        (Some(path), None) => format!("{path}#{}", entity.entity_index),
        (None, Some(name)) => name.clone(),
        (None, None) => format!("#{}", entity.entity_index),
    }
}

fn plural<'a>(count: usize, singular: &'a str, plural: &'a str) -> &'a str {
    if count == 1 { singular } else { plural }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::{FilterOptions, apply_filters};
    use wasm_abi_core::model::AnalysisReport;
    use wasm_abi_core::{
        AbiEvidence, AbiProfile, CoreExport, CoreImport, CoreInstanceNode, EntityKind,
        EntitySignature, ExecutionModel, FuncSignature, MemorySignature, ModuleRole,
        ModuleWitInterface, RoleEvidence, StringEncoding, WiringEdge, WitDirection, WitInterfaceId,
    };

    fn rich_component_report() -> AnalysisReport {
        let mut user = CoreModuleInfo {
            path: "module[0]".to_string(),
            index: 0,
            byte_size: 512,
            name: Some("greeter".to_string()),
            abi_profiles: vec![AbiProfile::CanonicalAbi],
            abi_evidence: vec![AbiEvidence {
                profile: AbiProfile::CanonicalAbi,
                symbol: "cabi_realloc".to_string(),
                reason: "Canonical ABI allocator export".to_string(),
            }],
            execution_models: vec![ExecutionModel::Reactor],
            imports: vec![CoreImport {
                module: "acme:demo/log".to_string(),
                name: "info".to_string(),
                kind: EntityKind::Func,
                index: 0,
                signature: EntitySignature::Func(FuncSignature {
                    type_index: 0,
                    params: vec!["i32".to_string(), "i32".to_string()],
                    results: vec![],
                }),
            }],
            exports: vec![
                CoreExport {
                    name: "cabi_realloc".to_string(),
                    kind: EntityKind::Func,
                    index: 1,
                    signature: Some(EntitySignature::Func(FuncSignature {
                        type_index: 1,
                        params: vec![
                            "i32".to_string(),
                            "i32".to_string(),
                            "i32".to_string(),
                            "i32".to_string(),
                        ],
                        results: vec!["i32".to_string()],
                    })),
                },
                CoreExport {
                    name: "memory".to_string(),
                    kind: EntityKind::Memory,
                    index: 0,
                    signature: Some(EntitySignature::Memory(MemorySignature {
                        initial: 1,
                        maximum: Some(16),
                        memory64: false,
                        shared: false,
                        page_size_log2: None,
                    })),
                },
            ],
            role: Some(ModuleRoleInfo {
                role: ModuleRole::User,
                adapter_subtype: None,
                evidence: vec![RoleEvidence {
                    confidence: EvidenceConfidence::Deterministic,
                    signal: "default-user".to_string(),
                    detail: "application logic module".to_string(),
                }],
            }),
            ..CoreModuleInfo::default()
        };
        user.wit_interfaces.push(ModuleWitInterface {
            id: WitInterfaceId::parse("acme:demo/greeter"),
            direction: WitDirection::Export,
            scope: BoundaryScope::Host,
            items: vec!["greet".to_string()],
            via_canonical_op: Some("lift".to_string()),
        });
        user.canonical_ops.push(CanonicalOpInfo {
            index: 0,
            op: "lift".to_string(),
            is_async: true,
            options: CanonicalOptions {
                string_encoding: Some(StringEncoding::Utf8),
                memory: Some(CoreEntityRef {
                    module_index: Some(0),
                    module_path: Some("module[0]".to_string()),
                    instance_id: Some("core-inst[0]".to_string()),
                    entity_index: 0,
                    export_name: Some("memory".to_string()),
                }),
                realloc: Some(CoreEntityRef {
                    module_index: Some(0),
                    module_path: Some("module[0]".to_string()),
                    instance_id: Some("core-inst[0]".to_string()),
                    entity_index: 1,
                    export_name: Some("cabi_realloc".to_string()),
                }),
                post_return: Some(CoreEntityRef {
                    module_index: Some(0),
                    module_path: Some("module[0]".to_string()),
                    instance_id: Some("core-inst[0]".to_string()),
                    entity_index: 2,
                    export_name: Some("cabi_post_greet".to_string()),
                }),
                is_async: true,
                callback: None,
                core_type: None,
                gc: false,
            },
            core_func: None,
            component_func_index: None,
            resource_type_index: None,
            type_index: None,
            associated_modules: vec!["module[0]".to_string()],
        });

        let root = ComponentNode {
            path: "root".to_string(),
            byte_size: 1024,
            core_modules: vec![user],
            wit_interfaces: vec![WitInterfaceInfo {
                id: WitInterfaceId::parse("acme:demo/greeter"),
                direction: WitDirection::Export,
                scope: BoundaryScope::Host,
                items: Vec::new(),
            }],
            wiring: WiringGraph {
                core_instances: vec![CoreInstanceNode {
                    id: "core-inst[0]".to_string(),
                    index: 0,
                    kind: CoreInstanceKind::Instantiate {
                        module_index: 0,
                        module_path: "module[0]".to_string(),
                    },
                }],
                component_instances: Vec::new(),
                edges: vec![WiringEdge {
                    id: "edge[0]".to_string(),
                    target_instance_id: "core-inst[0]".to_string(),
                    target_module_index: 0,
                    target_module_path: "module[0]".to_string(),
                    import_module: "acme:demo/log".to_string(),
                    import_name: Some("info".to_string()),
                    source: WiringSource::CanonicalOp {
                        canonical_index: 0,
                        op_name: "lower".to_string(),
                        target_interface: Some("acme:demo/log".to_string()),
                        target_item: Some("info".to_string()),
                    },
                }],
                module_instantiation_counts: [(0, 1)].into_iter().collect(),
                has_multi_instantiation: false,
            },
            ..ComponentNode::default()
        };

        AnalysisReport::from_component(1024, root)
    }

    #[test]
    fn text_renders_summary_verbose_wiring_and_respects_color() {
        let report = rich_component_report();
        let filtered = apply_filters(&report, &FilterOptions::default()).unwrap();

        let plain = render_text(
            &filtered,
            TextRenderOptions {
                verbose: true,
                wiring: true,
                color: false,
                diagnostics_only: false,
                section_summary: false,
            },
        );
        assert!(!plain.contains('\x1b'), "no ANSI escapes when color=false");
        assert!(plain.contains("Component (1024 bytes, 1 core module)"));
        assert!(plain.contains("module[0] \"greeter\""));
        assert!(plain.contains("[role: user]"));
        assert!(plain.contains("encoding=utf8"));
        assert!(plain.contains("realloc=module[0]::cabi_realloc"));
        assert!(plain.contains("post-return=module[0]::cabi_post_greet"));
        assert!(plain.contains("async"));
        assert!(plain.contains("Wiring:"));
        assert!(plain.contains("canon[0] lower acme:demo/log#info"));
        assert!(plain.contains("func acme:demo/log::info : (i32, i32)"));

        let colored = render_text(
            &filtered,
            TextRenderOptions {
                verbose: false,
                wiring: false,
                color: true,
                diagnostics_only: false,
                section_summary: false,
            },
        );
        assert!(
            colored.contains('\x1b'),
            "ANSI escapes emitted when color=true"
        );
        assert!(
            !colored.contains("Wiring:"),
            "wiring hidden without --wiring"
        );
    }

    #[test]
    fn text_renders_diagnostics_severities_colors_only_warnings_and_empty_mode() {
        let mut report = rich_component_report();
        // Empty diagnostics in --diagnostics mode
        let clean = apply_filters(&report, &FilterOptions::default()).unwrap();
        let clean_diag_text = render_text(
            &clean,
            TextRenderOptions {
                diagnostics_only: true,
                ..TextRenderOptions::default()
            },
        );
        assert!(clean_diag_text.contains("Component (1024 bytes, 1 core module)"));
        assert!(clean_diag_text.contains("Diagnostics: none"));
        assert!(!clean_diag_text.contains("module[0] \"greeter\""));

        // Populate error, warning, and info diagnostics
        report.diagnostics = vec![
            Diagnostic {
                code: "ABI001".to_string(),
                severity: DiagnosticSeverity::Error,
                scope: "module[0]".to_string(),
                message: "invalid cabi_realloc signature".to_string(),
                evidence: vec!["actual: (i32, i32) -> i32".to_string()],
            },
            Diagnostic {
                code: "ABI002".to_string(),
                severity: DiagnosticSeverity::Warning,
                scope: "root".to_string(),
                message: "mixed string encodings".to_string(),
                evidence: vec!["encoding utf8: module[0]".to_string()],
            },
            Diagnostic {
                code: "INFO001".to_string(),
                severity: DiagnosticSeverity::Info,
                scope: "root".to_string(),
                message: "informational note".to_string(),
                evidence: Vec::new(),
            },
        ];
        report.recompute_summary();

        // Plain diagnostics-only snapshot
        let all = apply_filters(&report, &FilterOptions::default()).unwrap();
        let plain = render_text(
            &all,
            TextRenderOptions {
                diagnostics_only: true,
                color: false,
                ..TextRenderOptions::default()
            },
        );
        assert!(!plain.contains('\x1b'));
        assert_eq!(
            plain,
            concat!(
                "Component (1024 bytes, 1 core module) [1 error, 1 warning, 1 info]\n",
                "Diagnostics (3: 1 error, 1 warning, 1 info):\n",
                "  - [error] ABI001 (module[0]): invalid cabi_realloc signature\n",
                "      evidence: actual: (i32, i32) -> i32\n",
                "  - [warning] ABI002 (root): mixed string encodings\n",
                "      evidence: encoding utf8: module[0]\n",
                "  - [info] INFO001 (root): informational note\n",
            )
        );

        // Colored diagnostics output uses red (31), yellow (33), and cyan (36)
        let colored = render_text(
            &all,
            TextRenderOptions {
                diagnostics_only: true,
                color: true,
                ..TextRenderOptions::default()
            },
        );
        assert!(colored.contains("\x1b[31m[error]\x1b[0m"));
        assert!(colored.contains("\x1b[33m[warning]\x1b[0m"));
        assert!(colored.contains("\x1b[36m[info]\x1b[0m"));

        // --only-warnings excludes info and updates counts + filter note
        let warn_only = apply_filters(
            &report,
            &FilterOptions {
                only_warnings: true,
                ..FilterOptions::default()
            },
        )
        .unwrap();
        let warn_text = render_text(
            &warn_only,
            TextRenderOptions {
                diagnostics_only: true,
                color: false,
                ..TextRenderOptions::default()
            },
        );
        assert!(warn_text.contains("Component (1024 bytes, 1 core module) [1 error, 1 warning]"));
        assert!(warn_text.contains("Filter: only-warnings (hidden 1 info)"));
        assert!(warn_text.contains("Diagnostics (2: 1 error, 1 warning):"));
        assert!(warn_text.contains("ABI001"));
        assert!(warn_text.contains("ABI002"));
        assert!(!warn_text.contains("INFO001"));
    }

    #[test]
    fn text_renders_producers_features_low_level_abi_and_section_summary() {
        use wasm_abi_core::{
            LowLevelSymbol, LowLevelSymbolCategory, MemoryProfile, ProducerEntry,
            StackAllocatorProfile, SymbolDirection, TableSignature, TargetFeaturePrefix,
        };

        let mut module = CoreModuleInfo {
            path: "module[0]".to_string(),
            index: 0,
            byte_size: 256,
            abi_profiles: vec![AbiProfile::CustomCore],
            producers: vec![ProducersField {
                field: "language".to_string(),
                entries: vec![ProducerEntry {
                    name: "Rust".to_string(),
                    version: "1.88.0".to_string(),
                }],
            }],
            declared_target_features: vec![
                TargetFeature {
                    prefix: TargetFeaturePrefix::Used,
                    name: "simd128".to_string(),
                },
                TargetFeature {
                    prefix: TargetFeaturePrefix::Disallowed,
                    name: "atomics".to_string(),
                },
            ],
            observed_features: vec!["bulk-memory".to_string(), "simd128".to_string()],
            sections: vec![
                SectionInfo {
                    name: "type".to_string(),
                    offset: 8,
                    byte_size: 16,
                },
                SectionInfo {
                    name: "code".to_string(),
                    offset: 24,
                    byte_size: 84,
                },
            ],
            low_level_abi: LowLevelAbiProfile {
                memory: MemoryProfile {
                    count: 1,
                    memories: vec![MemoryEntry {
                        index: 0,
                        origin: MemoryOrigin::Defined,
                        import_module: None,
                        import_name: None,
                        exported_names: vec!["memory".to_string()],
                        signature: MemorySignature {
                            initial: 1,
                            maximum: Some(4),
                            memory64: false,
                            shared: false,
                            page_size_log2: None,
                        },
                    }],
                    has_memory32: true,
                    has_memory64: false,
                    has_shared_memory: false,
                    has_multi_memory: false,
                },
                stack_allocator: StackAllocatorProfile {
                    symbols: vec![LowLevelSymbol {
                        name: "__stack_pointer".to_string(),
                        module: None,
                        direction: SymbolDirection::Export,
                        kind: EntityKind::Global,
                        category: LowLevelSymbolCategory::Stack,
                        signature_display: "global (mut i32)".to_string(),
                        signature: None,
                    }],
                },
                lifecycle: LifecycleProfile {
                    execution_models: vec![ExecutionModel::Reactor],
                    has_start_section: false,
                    start_function: None,
                    has_command_entry: false,
                    has_reactor_init: true,
                    has_ctors: true,
                    has_dtors: false,
                    has_thread_start: false,
                    has_indirect_function_table: true,
                    indirect_table: Some(TableSignature {
                        element_type: "funcref".to_string(),
                        initial: 4,
                        maximum: None,
                        table64: false,
                        shared: false,
                    }),
                },
            },
            ..CoreModuleInfo::default()
        };

        let report = AnalysisReport::from_core_module(256, module.clone());
        let filtered = apply_filters(&report, &FilterOptions::default()).unwrap();

        let summary_text = render_text(
            &filtered,
            TextRenderOptions {
                section_summary: true,
                ..TextRenderOptions::default()
            },
        );
        assert!(summary_text.contains("Producers:"));
        assert!(summary_text.contains("language: Rust=1.88.0"));
        assert!(summary_text.contains("Target features: +simd128, -atomics"));
        assert!(summary_text.contains("Observed features: bulk-memory, simd128"));
        assert!(
            summary_text.contains("Memory (1): mem[0] memory32 1..4 (defined, export: memory)")
        );
        assert!(summary_text.contains("Low-level symbols: __stack_pointer"));
        assert!(
            summary_text.contains(
                "Lifecycle: _initialize, __wasm_call_ctors, indirect-table (4.. funcref)"
            )
        );
        assert!(summary_text.contains("Section summary (2 sections, 100 bytes total):"));
        assert!(summary_text.contains("- type: 16 bytes"));
        assert!(summary_text.contains("- code: 84 bytes"));

        // Verbose expands low-level symbol signatures
        let verbose_text = render_text(
            &filtered,
            TextRenderOptions {
                verbose: true,
                ..TextRenderOptions::default()
            },
        );
        assert!(
            verbose_text.contains("- [stack] export global __stack_pointer : global (mut i32)")
        );

        // Stripped module: declared_target_features is empty, observed_features is non-empty
        module.declared_target_features.clear();
        let stripped_report = AnalysisReport::from_core_module(256, module);
        let stripped_filtered = apply_filters(&stripped_report, &FilterOptions::default()).unwrap();
        let stripped_text = render_text(&stripped_filtered, TextRenderOptions::default());
        assert!(stripped_text.contains("Target features: none"));
        assert!(stripped_text.contains("Observed features: bulk-memory, simd128"));
        assert!(!stripped_text.contains("Section summary"));
    }
}
