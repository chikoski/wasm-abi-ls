pub mod canonical;
pub mod core_section;
pub mod diagnostics;
pub mod error;
pub mod features;
pub mod lowlevel;
pub mod model;
pub mod parser;
pub mod profile;
pub mod roles;
pub mod wiring;
pub mod wit;

#[cfg(test)]
pub mod test_helpers;

use std::path::Path;

pub use error::{AbiError, ParseErrorKind};
pub use model::{
    AbiEvidence, AbiProfile, AdapterSubtype, AnalysisReport, BoundaryScope, CanonicalOpInfo,
    CanonicalOptions, ComponentExport, ComponentImport, ComponentInstanceKind,
    ComponentInstanceNode, ComponentItemKind, ComponentNode, CoreEntityRef, CoreExport, CoreImport,
    CoreInstanceKind, CoreInstanceNode, CoreModuleInfo, CoreTypeDef, CoreTypeKind, Diagnostic,
    DiagnosticSeverity, EntityKind, EntitySignature, EvidenceConfidence, ExecutionModel,
    FuncSignature, GlobalSignature, InputKind, LifecycleProfile, LogicalWitRelation,
    LowLevelAbiProfile, LowLevelSymbol, LowLevelSymbolCategory, MemoryEntry, MemoryOrigin,
    MemoryProfile, MemorySignature, ModuleRole, ModuleRoleInfo, ModuleWitInterface, ProducerEntry,
    ProducersField, ReportSummary, RoleEvidence, SCHEMA_VERSION, SectionInfo,
    StackAllocatorProfile, StringEncoding, SymbolDirection, TableSignature, TagSignature,
    TargetFeature, TargetFeaturePrefix, WiringEdge, WiringGraph, WiringSource, WitDirection,
    WitInterfaceId, WitInterfaceInfo, WitItem, WitItemKind, WitModuleMapping,
};

/// Analyzes an in-memory WebAssembly Core module or Component binary.
pub fn analyze_bytes(bytes: &[u8]) -> Result<AnalysisReport, AbiError> {
    let mut report = parser::parse_bytes(bytes)?;

    if let Some(root) = report.root_component.as_mut() {
        wiring::analyze_component(bytes, root)?;
        canonical::analyze_component(bytes, root)?;
        wit::analyze_component(bytes, root)?;
    }

    for module in report.all_core_modules_mut() {
        profile::classify_core_module(module);
        lowlevel::analyze_core_module(module);
    }

    if let Some(root) = report.root_component.as_mut() {
        roles::classify_component_roles(root);
    }

    report.diagnostics = diagnostics::analyze_report(&report);
    report.recompute_summary();
    Ok(report)
}

/// Reads a file from disk and analyzes it as a WebAssembly Core module or Component binary.
pub fn analyze_file(path: impl AsRef<Path>) -> Result<AnalysisReport, AbiError> {
    let path_ref = path.as_ref();
    let bytes = std::fs::read(path_ref).map_err(|source| AbiError::Io {
        path: path_ref.display().to_string(),
        source,
    })?;
    analyze_bytes(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analyze_file_reports_io_error_for_missing_path() {
        let err = analyze_file("/nonexistent/path/to/missing.wasm").expect_err("must fail");
        assert!(err.is_io());
        assert_eq!(err.parse_error_kind(), None);
    }
}
