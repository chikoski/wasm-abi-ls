use serde::Serialize;
use wasm_abi_core::model::AnalysisReport;

use crate::filter::{FilterSummary, FilteredReport};

#[derive(Serialize)]
struct JsonEnvelope<'a> {
    #[serde(flatten)]
    report: &'a AnalysisReport,
    #[serde(skip_serializing_if = "Option::is_none")]
    filter: Option<&'a FilterSummary>,
}

/// Renders the analysis report as pretty-printed JSON suitable for `jq`.
///
/// Preserves full Phase 1 schema compatibility (`schema_version`, `input_kind`,
/// `file_size`, `summary`, `core_module` / `root_component`) while exposing all
/// Phase 2 fields (`wiring`, `canonical_ops`, `wit_interfaces`, `wit_mappings`,
/// `logical_wit_relations`, `role`) and optional `filter` metadata when filtered.
pub fn render_json(filtered: &FilteredReport) -> Result<String, serde_json::Error> {
    let envelope = JsonEnvelope {
        report: &filtered.report,
        filter: if filtered.active {
            Some(&filtered.summary)
        } else {
            None
        },
    };
    serde_json::to_string_pretty(&envelope)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::{FilterOptions, apply_filters};
    use wasm_abi_core::{CoreModuleInfo, SCHEMA_VERSION};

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
        let json = render_json(&filtered).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();

        assert_eq!(value["schema_version"], SCHEMA_VERSION);
        assert_eq!(value["input_kind"], "core-module");
        assert_eq!(value["file_size"], 64);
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
                ..CoreModuleInfo::default()
            },
        );
        let filtered = apply_filters(
            &report,
            &FilterOptions {
                module: Some("0".to_string()),
                ..FilterOptions::default()
            },
        )
        .unwrap();
        let json = render_json(&filtered).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();

        assert_eq!(value["schema_version"], SCHEMA_VERSION);
        assert_eq!(value["filter"]["module"], "0");
        assert_eq!(value["filter"]["matched_core_modules"], 1);
    }
}
