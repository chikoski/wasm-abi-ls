use serde::Serialize;
use wasm_abi_core::model::AnalysisReport;
use wasm_abi_core::{Diagnostic, InputKind, ReportSummary};

use crate::filter::{FilterSummary, FilteredReport};

/// Options controlling JSON output rendering.
#[derive(Debug, Clone, Copy, Default)]
pub struct JsonRenderOptions {
    pub diagnostics_only: bool,
}

#[derive(Serialize)]
struct JsonEnvelope<'a> {
    #[serde(flatten)]
    report: &'a AnalysisReport,
    #[serde(skip_serializing_if = "Option::is_none")]
    filter: Option<&'a FilterSummary>,
}

#[derive(Serialize)]
struct DiagnosticsJsonEnvelope<'a> {
    schema_version: &'a str,
    input_kind: InputKind,
    file_size: usize,
    summary: &'a ReportSummary,
    diagnostics: &'a [Diagnostic],
    #[serde(skip_serializing_if = "Option::is_none")]
    filter: Option<&'a FilterSummary>,
}

/// Renders the analysis report as pretty-printed JSON suitable for `jq`.
///
/// Preserves full Phase 1/2 schema compatibility (`schema_version`, `input_kind`,
/// `file_size`, `summary`, `core_module` / `root_component`) while exposing all
/// Phase 3 fields (`diagnostics`, `low_level_abi`, `declared_target_features`,
/// `observed_features`, `producers`) and optional `filter` metadata when filtered.
/// When `opts.diagnostics_only` is enabled, emits a diagnostic-focused envelope
/// omitting the full `core_module` / `root_component` trees.
pub fn render_json(
    filtered: &FilteredReport,
    opts: JsonRenderOptions,
) -> Result<String, serde_json::Error> {
    let filter = filtered.active.then_some(&filtered.summary);
    if opts.diagnostics_only {
        let envelope = DiagnosticsJsonEnvelope {
            schema_version: &filtered.report.schema_version,
            input_kind: filtered.report.input_kind,
            file_size: filtered.report.file_size,
            summary: &filtered.report.summary,
            diagnostics: &filtered.report.diagnostics,
            filter,
        };
        return serde_json::to_string_pretty(&envelope);
    }

    let envelope = JsonEnvelope {
        report: &filtered.report,
        filter,
    };
    serde_json::to_string_pretty(&envelope)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::{FilterOptions, apply_filters};
    use wasm_abi_core::{
        AbiProfile, CoreModuleInfo, Diagnostic, DiagnosticSeverity, SCHEMA_VERSION,
    };

    #[test]
    fn unfiltered_json_includes_schema_version_and_omits_filter_key() {
        let report = AnalysisReport::from_core_module(
            64,
            CoreModuleInfo {
                path: "module[0]".to_string(),
                index: 0,
                byte_size: 64,
                ..CoreModuleInfo::default()
            },
        );
        let filtered = apply_filters(&report, &FilterOptions::default()).unwrap();
        let json = render_json(&filtered, JsonRenderOptions::default()).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();

        assert_eq!(value["schema_version"], SCHEMA_VERSION);
        assert_eq!(value["input_kind"], "core-module");
        assert_eq!(value["file_size"], 64);
        assert!(value["diagnostics"].is_array());
        assert!(value.get("filter").is_none());
    }

    #[test]
    fn filtered_json_includes_filter_metadata() {
        let report = AnalysisReport::from_core_module(
            64,
            CoreModuleInfo {
                path: "module[0]".to_string(),
                index: 0,
                byte_size: 64,
                abi_profiles: vec![AbiProfile::WasiPreview1],
                ..CoreModuleInfo::default()
            },
        );
        let filtered = apply_filters(
            &report,
            &FilterOptions {
                module: Some("0".to_string()),
                abi: Some(AbiProfile::WasiPreview1),
                ..FilterOptions::default()
            },
        )
        .unwrap();
        let json = render_json(&filtered, JsonRenderOptions::default()).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();

        assert_eq!(value["schema_version"], SCHEMA_VERSION);
        assert_eq!(value["filter"]["module"], "0");
        assert_eq!(value["filter"]["abi"], "wasi-preview1");
        assert_eq!(value["filter"]["matched_core_modules"], 1);
    }

    #[test]
    fn diagnostics_only_json_focuses_on_summary_and_diagnostics() {
        let mut report = AnalysisReport::from_core_module(
            64,
            CoreModuleInfo {
                path: "module[0]".to_string(),
                index: 0,
                byte_size: 64,
                ..CoreModuleInfo::default()
            },
        );
        report.diagnostics = vec![
            Diagnostic {
                code: "ABI001".to_string(),
                severity: DiagnosticSeverity::Error,
                scope: "module[0]".to_string(),
                message: "bad realloc".to_string(),
                evidence: vec!["export: module[0]::cabi_realloc".to_string()],
            },
            Diagnostic {
                code: "INFO001".to_string(),
                severity: DiagnosticSeverity::Info,
                scope: "module[0]".to_string(),
                message: "note".to_string(),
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
        .unwrap();
        let json = render_json(
            &filtered,
            JsonRenderOptions {
                diagnostics_only: true,
            },
        )
        .unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();

        assert_eq!(value["schema_version"], SCHEMA_VERSION);
        assert_eq!(value["input_kind"], "core-module");
        assert!(value.get("core_module").is_none());
        assert!(value.get("root_component").is_none());
        assert_eq!(value["summary"]["diagnostic_count"], 1);
        assert_eq!(value["summary"]["error_count"], 1);
        assert_eq!(value["summary"]["info_count"], 0);
        assert_eq!(value["diagnostics"].as_array().unwrap().len(), 1);
        assert_eq!(value["diagnostics"][0]["code"], "ABI001");
        assert_eq!(value["filter"]["only_warnings"], true);
        assert_eq!(value["filter"]["hidden_info_diagnostics"], 1);
    }
}
