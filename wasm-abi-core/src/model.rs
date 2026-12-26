use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

/// Current JSON report schema version.
pub const SCHEMA_VERSION: &str = "1.0";

/// Top-level input classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InputKind {
    CoreModule,
    Component,
}

impl InputKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::CoreModule => "core-module",
            Self::Component => "component",
        }
    }
}

impl fmt::Display for InputKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Complete analysis result returned by `wasm-abi-core`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisReport {
    pub schema_version: String,
    pub input_kind: InputKind,
    pub file_size: usize,
    pub summary: ReportSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub core_module: Option<CoreModuleInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root_component: Option<ComponentNode>,
    #[serde(default)]
    pub diagnostics: Vec<Diagnostic>,
}

impl AnalysisReport {
    pub fn from_core_module(file_size: usize, module: CoreModuleInfo) -> Self {
        let mut report = Self {
            schema_version: SCHEMA_VERSION.to_string(),
            input_kind: InputKind::CoreModule,
            file_size,
            summary: ReportSummary::default(),
            core_module: Some(module),
            root_component: None,
            diagnostics: Vec::new(),
        };
        report.recompute_summary();
        report
    }

    pub fn from_component(file_size: usize, root: ComponentNode) -> Self {
        let mut report = Self {
            schema_version: SCHEMA_VERSION.to_string(),
            input_kind: InputKind::Component,
            file_size,
            summary: ReportSummary::default(),
            core_module: None,
            root_component: Some(root),
            diagnostics: Vec::new(),
        };
        report.recompute_summary();
        report
    }

    /// Recomputes aggregate counts and flags from the current tree and diagnostics.
    pub fn recompute_summary(&mut self) {
        let mut summary = ReportSummary::default();
        match (&self.core_module, &self.root_component) {
            (Some(module), _) => {
                summary.core_module_count = 1;
                summary.has_shared_memory = module.has_shared_memory;
                summary.has_memory64 = module.has_memory64;
                summary.has_multi_memory = module.has_multi_memory;
            }
            (_, Some(root)) => {
                accumulate_component_summary(root, &mut summary, true);
            }
            (None, None) => {}
        }
        summary.diagnostic_count = self.diagnostics.len();
        for diag in &self.diagnostics {
            match diag.severity {
                DiagnosticSeverity::Error => summary.error_count += 1,
                DiagnosticSeverity::Warning => summary.warning_count += 1,
                DiagnosticSeverity::Info => summary.info_count += 1,
            }
        }
        self.summary = summary;
    }

    /// Returns true if any diagnostic has `Error` severity.
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == DiagnosticSeverity::Error)
    }

    /// Returns true if any diagnostic has `Warning` severity.
    pub fn has_warnings(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == DiagnosticSeverity::Warning)
    }

    /// Returns references to all Core modules in deterministic traversal order.
    pub fn all_core_modules(&self) -> Vec<&CoreModuleInfo> {
        let mut out = Vec::new();
        if let Some(m) = &self.core_module {
            out.push(m);
        }
        if let Some(root) = &self.root_component {
            collect_core_modules(root, &mut out);
        }
        out
    }

    /// Returns mutable references to all Core modules in deterministic traversal order.
    pub fn all_core_modules_mut(&mut self) -> Vec<&mut CoreModuleInfo> {
        let mut out = Vec::new();
        if let Some(m) = &mut self.core_module {
            out.push(m);
        }
        if let Some(root) = &mut self.root_component {
            collect_core_modules_mut(root, &mut out);
        }
        out
    }

    /// Returns references to all Component nodes (root first, then nested components recursively).
    pub fn all_components(&self) -> Vec<&ComponentNode> {
        let mut out = Vec::new();
        if let Some(root) = &self.root_component {
            collect_components(root, &mut out);
        }
        out
    }
}

fn accumulate_component_summary(node: &ComponentNode, summary: &mut ReportSummary, is_root: bool) {
    if !is_root {
        summary.nested_component_count += 1;
    }
    if node.wiring.has_multi_instantiation {
        summary.has_multi_instantiation = true;
    }
    for m in &node.core_modules {
        summary.core_module_count += 1;
        summary.has_shared_memory |= m.has_shared_memory;
        summary.has_memory64 |= m.has_memory64;
        summary.has_multi_memory |= m.has_multi_memory;
    }
    for nested in &node.nested_components {
        accumulate_component_summary(nested, summary, false);
    }
}

fn collect_core_modules<'a>(node: &'a ComponentNode, out: &mut Vec<&'a CoreModuleInfo>) {
    for m in &node.core_modules {
        out.push(m);
    }
    for nested in &node.nested_components {
        collect_core_modules(nested, out);
    }
}

fn collect_core_modules_mut<'a>(
    node: &'a mut ComponentNode,
    out: &mut Vec<&'a mut CoreModuleInfo>,
) {
    for m in &mut node.core_modules {
        out.push(m);
    }
    for nested in &mut node.nested_components {
        collect_core_modules_mut(nested, out);
    }
}

fn collect_components<'a>(node: &'a ComponentNode, out: &mut Vec<&'a ComponentNode>) {
    out.push(node);
    for nested in &node.nested_components {
        collect_components(nested, out);
    }
}

/// Aggregate summary statistics across the analyzed binary.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportSummary {
    pub core_module_count: usize,
    pub nested_component_count: usize,
    pub has_multi_instantiation: bool,
    pub has_shared_memory: bool,
    pub has_memory64: bool,
    pub has_multi_memory: bool,
    #[serde(default)]
    pub diagnostic_count: usize,
    #[serde(default)]
    pub error_count: usize,
    #[serde(default)]
    pub warning_count: usize,
    #[serde(default)]
    pub info_count: usize,
}

/// Severity level for an ABI contract or compatibility diagnostic (Issue #16).
///
/// Variant order defines deterministic severity ordering: `Error < Warning < Info`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Info,
}

impl DiagnosticSeverity {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
        }
    }
}

impl fmt::Display for DiagnosticSeverity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Structured ABI contract or cross-module compatibility diagnostic (Issue #16).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub code: String,
    pub severity: DiagnosticSeverity,
    pub scope: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
}

/// Binary section location and size metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SectionInfo {
    pub name: String,
    pub offset: usize,
    pub byte_size: usize,
}

/// Core Wasm entity kinds for imports and exports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EntityKind {
    Func,
    Table,
    Memory,
    Global,
    Tag,
}

impl EntityKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Func => "func",
            Self::Table => "table",
            Self::Memory => "memory",
            Self::Global => "global",
            Self::Tag => "tag",
        }
    }
}

impl fmt::Display for EntityKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Parsed type definition from a Core Wasm TypeSection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreTypeDef {
    pub index: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rec_group_index: Option<u32>,
    pub kind: CoreTypeKind,
    pub display: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum CoreTypeKind {
    Func {
        params: Vec<String>,
        results: Vec<String>,
    },
    Struct {
        field_count: usize,
        detail: String,
    },
    Array {
        detail: String,
    },
    Cont {
        detail: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FuncSignature {
    pub type_index: u32,
    pub params: Vec<String>,
    pub results: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableSignature {
    pub element_type: String,
    pub initial: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub maximum: Option<u64>,
    pub table64: bool,
    pub shared: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemorySignature {
    pub initial: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub maximum: Option<u64>,
    pub memory64: bool,
    pub shared: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_size_log2: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlobalSignature {
    pub value_type: String,
    pub mutable: bool,
    pub shared: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagSignature {
    pub type_index: u32,
    pub params: Vec<String>,
    pub results: Vec<String>,
}

/// Typed signature for any of the 5 Core Wasm entity kinds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum EntitySignature {
    Func(FuncSignature),
    Table(TableSignature),
    Memory(MemorySignature),
    Global(GlobalSignature),
    Tag(TagSignature),
}

impl EntitySignature {
    pub fn entity_kind(&self) -> EntityKind {
        match self {
            Self::Func(_) => EntityKind::Func,
            Self::Table(_) => EntityKind::Table,
            Self::Memory(_) => EntityKind::Memory,
            Self::Global(_) => EntityKind::Global,
            Self::Tag(_) => EntityKind::Tag,
        }
    }

    pub fn format_signature(&self) -> String {
        match self {
            Self::Func(f) => format_func_sig(&f.params, &f.results),
            Self::Table(t) => {
                let mut parts = Vec::new();
                if t.table64 {
                    parts.push("i64".to_string());
                }
                if t.shared {
                    parts.push("shared".to_string());
                }
                parts.push(t.initial.to_string());
                if let Some(max) = t.maximum {
                    parts.push(max.to_string());
                }
                parts.push(t.element_type.clone());
                format!("table {}", parts.join(" "))
            }
            Self::Memory(m) => {
                let mut parts = Vec::new();
                if m.memory64 {
                    parts.push("memory64".to_string());
                }
                parts.push(m.initial.to_string());
                if let Some(max) = m.maximum {
                    parts.push(max.to_string());
                }
                if m.shared {
                    parts.push("shared".to_string());
                }
                format!("memory {}", parts.join(" "))
            }
            Self::Global(g) => {
                let ty = if g.mutable {
                    format!("(mut {})", g.value_type)
                } else {
                    g.value_type.clone()
                };
                if g.shared {
                    format!("global shared {ty}")
                } else {
                    format!("global {ty}")
                }
            }
            Self::Tag(t) => format!("tag {}", format_func_sig(&t.params, &t.results)),
        }
    }
}

pub fn format_func_sig(params: &[String], results: &[String]) -> String {
    let p = params.join(", ");
    match results.len() {
        0 => format!("({p})"),
        1 => format!("({p}) -> {}", results[0]),
        _ => format!("({p}) -> ({})", results.join(", ")),
    }
}

/// Core Wasm import entry with full typed signature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreImport {
    pub module: String,
    pub name: String,
    pub kind: EntityKind,
    pub index: u32,
    pub signature: EntitySignature,
}

impl CoreImport {
    pub fn qualified_name(&self) -> String {
        format!("{}::{}", self.module, self.name)
    }
}

/// Core Wasm export entry with resolved typed signature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreExport {
    pub name: String,
    pub kind: EntityKind,
    pub index: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<EntitySignature>,
}

/// Entry inside a WebAssembly `producers` custom section.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProducerEntry {
    pub name: String,
    pub version: String,
}

/// Field group inside a WebAssembly `producers` custom section (e.g. `language`, `processed-by`, `sdk`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProducersField {
    pub field: String,
    pub entries: Vec<ProducerEntry>,
}

/// Prefix specifier for an entry in a WebAssembly `target_features` custom section (Issue #14).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TargetFeaturePrefix {
    /// `'+'` (`0x2b`): feature is used by the module.
    Used,
    /// `'-'` (`0x2d`): feature is disallowed by the module.
    Disallowed,
    /// `'='` (`0x3d`): feature is required by the module.
    Required,
}

impl TargetFeaturePrefix {
    /// Decodes a raw `target_features` prefix byte (`'+'`, `'-'`, or `'='`).
    pub fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            b'+' => Some(Self::Used),
            b'-' => Some(Self::Disallowed),
            b'=' => Some(Self::Required),
            _ => None,
        }
    }

    /// Returns the single-character prefix (`'+'`, `'-'`, or `'='`).
    pub fn as_prefix_char(&self) -> char {
        match self {
            Self::Used => '+',
            Self::Disallowed => '-',
            Self::Required => '=',
        }
    }

    /// Returns the prefix string (`"+"`, `"-"`, or `"="`).
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Used => "+",
            Self::Disallowed => "-",
            Self::Required => "=",
        }
    }
}

impl fmt::Display for TargetFeaturePrefix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Declared entry in a WebAssembly `target_features` custom section (Issue #14).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TargetFeature {
    pub prefix: TargetFeaturePrefix,
    pub name: String,
}

impl TargetFeature {
    /// Formats this entry in canonical `target_features` syntax (e.g. `"+simd128"`, `"-atomics"`, `"=bulk-memory"`).
    pub fn formatted(&self) -> String {
        format!("{}{}", self.prefix.as_prefix_char(), self.name)
    }
}

impl fmt::Display for TargetFeature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", self.prefix.as_prefix_char(), self.name)
    }
}

/// High-level ABI profile classification for a Core Wasm module (Issue #7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AbiProfile {
    WasiPreview1,
    Emscripten,
    WasmBindgen,
    CanonicalAbi,
    CustomCore,
}

impl AbiProfile {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::WasiPreview1 => "wasi-preview1",
            Self::Emscripten => "emscripten",
            Self::WasmBindgen => "wasm-bindgen",
            Self::CanonicalAbi => "canonical-abi",
            Self::CustomCore => "custom-core",
        }
    }
}

impl fmt::Display for AbiProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Supporting symbol evidence for an ABI profile classification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbiEvidence {
    pub profile: AbiProfile,
    /// Import formatted as `<module>::<name>`, or export as bare `<name>`.
    pub symbol: String,
    pub reason: String,
}

/// Core Wasm execution model classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExecutionModel {
    Command,
    Reactor,
    StartSection,
    Library,
}

impl ExecutionModel {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Command => "command",
            Self::Reactor => "reactor",
            Self::StartSection => "start-section",
            Self::Library => "library",
        }
    }
}

impl fmt::Display for ExecutionModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Role of a Core module inside a Component (Issue #12).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModuleRole {
    User,
    Adapter,
    Shim,
    ResourceHelper,
}

impl ModuleRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Adapter => "adapter",
            Self::Shim => "shim",
            Self::ResourceHelper => "resource-helper",
        }
    }
}

impl fmt::Display for ModuleRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Subtype for WASI Preview 1 adapter modules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AdapterSubtype {
    Command,
    Reactor,
    Proxy,
    Unknown,
}

impl AdapterSubtype {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Command => "command",
            Self::Reactor => "reactor",
            Self::Proxy => "proxy",
            Self::Unknown => "unknown",
        }
    }
}

impl fmt::Display for AdapterSubtype {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Distinction between deterministic structural facts and heuristic role inference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EvidenceConfidence {
    Deterministic,
    Heuristic,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleEvidence {
    pub confidence: EvidenceConfidence,
    pub signal: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleRoleInfo {
    pub role: ModuleRole,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adapter_subtype: Option<AdapterSubtype>,
    pub evidence: Vec<RoleEvidence>,
}

/// Complete parsed and analyzed representation of a Core Wasm module.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreModuleInfo {
    pub path: String,
    pub index: u32,
    pub offset: usize,
    pub byte_size: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub sections: Vec<SectionInfo>,
    pub types: Vec<CoreTypeDef>,
    pub has_rec_group: bool,
    pub has_name_section: bool,
    pub has_start_section: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_function: Option<u32>,
    pub function_names: BTreeMap<u32, String>,
    pub defined_function_count: u32,
    pub memories: Vec<MemorySignature>,
    pub tables: Vec<TableSignature>,
    pub globals: Vec<GlobalSignature>,
    pub has_shared_memory: bool,
    pub has_memory64: bool,
    pub has_multi_memory: bool,
    pub imports: Vec<CoreImport>,
    pub exports: Vec<CoreExport>,
    pub producers: Vec<ProducersField>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub declared_target_features: Vec<TargetFeature>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub observed_features: Vec<String>,
    pub abi_profiles: Vec<AbiProfile>,
    pub abi_evidence: Vec<AbiEvidence>,
    pub execution_models: Vec<ExecutionModel>,
    pub wit_interfaces: Vec<ModuleWitInterface>,
    pub canonical_ops: Vec<CanonicalOpInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<ModuleRoleInfo>,
    #[serde(default)]
    pub low_level_abi: LowLevelAbiProfile,
}

/// Kind of item imported or exported at the Component boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ComponentItemKind {
    Module,
    Func,
    Value,
    Type,
    Instance,
    Component,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentImport {
    pub index: u32,
    pub name: String,
    pub kind: ComponentItemKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub type_summary: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentExport {
    pub index: u32,
    pub name: String,
    pub kind: ComponentItemKind,
    pub item_index: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_instance_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_module_path: Option<String>,
}

/// Core instance node inside a Component's wiring graph (Issue #9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreInstanceNode {
    pub id: String,
    pub index: u32,
    pub kind: CoreInstanceKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum CoreInstanceKind {
    Instantiate {
        module_index: u32,
        module_path: String,
    },
    FromExports {
        export_count: usize,
    },
}

/// Component instance node inside a Component's wiring graph (Issue #9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentInstanceNode {
    pub id: String,
    pub index: u32,
    pub kind: ComponentInstanceKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ComponentInstanceKind {
    Instantiate {
        component_index: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        component_path: Option<String>,
    },
    FromExports {
        export_count: usize,
    },
    Imported {
        import_name: String,
    },
}

/// Resolved origin of a Core module import argument in a Component instantiation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum WiringSource {
    CoreModuleExport {
        instance_id: String,
        module_index: u32,
        module_path: String,
        export_name: String,
    },
    CanonicalOp {
        canonical_index: u32,
        op_name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        target_interface: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        target_item: Option<String>,
    },
    ComponentImport {
        import_name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        item_name: Option<String>,
    },
    ComponentInstanceExport {
        instance_id: String,
        export_name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        source_component_path: Option<String>,
    },
    SyntheticInstance {
        instance_id: String,
        export_name: String,
    },
    Unknown {
        detail: String,
    },
}

/// Directed edge from a source item to a target Core module instance's import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WiringEdge {
    pub id: String,
    pub target_instance_id: String,
    pub target_module_index: u32,
    pub target_module_path: String,
    pub import_module: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub import_name: Option<String>,
    pub source: WiringSource,
}

/// Instantiation and alias wiring graph for a single Component scope.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WiringGraph {
    pub core_instances: Vec<CoreInstanceNode>,
    pub component_instances: Vec<ComponentInstanceNode>,
    pub edges: Vec<WiringEdge>,
    pub module_instantiation_counts: BTreeMap<u32, usize>,
    pub has_multi_instantiation: bool,
}

/// Canonical ABI string encoding option (Issue #10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StringEncoding {
    Utf8,
    Utf16,
    CompactUtf16,
}

impl StringEncoding {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Utf8 => "utf8",
            Self::Utf16 => "utf16",
            Self::CompactUtf16 => "compact-utf16",
        }
    }
}

impl fmt::Display for StringEncoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Reference to a Core entity (func/memory/etc.) resolved to its owning module when known.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreEntityRef {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub module_index: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub module_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
    pub entity_index: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub export_name: Option<String>,
}

/// Canonical ABI options attached to a canonical operation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanonicalOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub string_encoding: Option<StringEncoding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory: Option<CoreEntityRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub realloc: Option<CoreEntityRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub post_return: Option<CoreEntityRef>,
    pub is_async: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub callback: Option<CoreEntityRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub core_type: Option<u32>,
    pub gc: bool,
}

/// Parsed Canonical ABI operation (Issue #10).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanonicalOpInfo {
    pub index: u32,
    /// Standard Component Model op name, e.g. `"lift"`, `"lower"`, `"resource.new"`,
    /// `"resource.drop"`, `"resource.rep"`, `"stream.new"`, `"stream.write"`,
    /// `"future.read"`, `"subtask.cancel"`, `"subtask.drop"`, `"context.get"`, `"context.set"`.
    pub op: String,
    pub is_async: bool,
    pub options: CanonicalOptions,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub core_func: Option<CoreEntityRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub component_func_index: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_type_index: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub type_index: Option<u32>,
    pub associated_modules: Vec<String>,
}

/// Whether a WIT interface sits on the outer host boundary or is resolved internally.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BoundaryScope {
    Host,
    Internal,
}

impl BoundaryScope {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Internal => "internal",
        }
    }
}

impl fmt::Display for BoundaryScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Direction of a WIT interface relative to a component or module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WitDirection {
    Import,
    Export,
}

impl WitDirection {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Import => "import",
            Self::Export => "export",
        }
    }
}

impl fmt::Display for WitDirection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Structured WIT / WASI interface identifier (e.g. `wasi:cli/stdout@0.2.0` or `acme:demo/greeter`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct WitInterfaceId {
    pub raw: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interface: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

impl WitInterfaceId {
    /// Parses a Component import/export name into structured WIT components when it matches
    /// `[namespace:package/]interface[@version]`.
    pub fn parse(raw: &str) -> Self {
        let (without_ver, version) = match raw.rsplit_once('@') {
            Some((left, ver)) if !ver.is_empty() => (left, Some(ver.to_string())),
            _ => (raw, None),
        };
        let (ns_pkg, interface) = match without_ver.split_once('/') {
            Some((left, iface)) => (Some(left), Some(iface.to_string())),
            None => (None, Some(without_ver.to_string())),
        };
        let (namespace, package) = match ns_pkg.and_then(|s| s.split_once(':')) {
            Some((ns, pkg)) => (Some(ns.to_string()), Some(pkg.to_string())),
            None => (None, None),
        };
        Self {
            raw: raw.to_string(),
            namespace,
            package,
            interface,
            version,
        }
    }

    /// Returns true if this interface matches a query string by exact match,
    /// version prefix (e.g. `wasi:cli/stdout@0.3` matching `wasi:cli/stdout@0.3.0`),
    /// unversioned base name (`wasi:cli/stdout`), or substring match.
    pub fn matches_query(&self, query: &str) -> bool {
        if self.raw == query {
            return true;
        }
        if let Some(rest) = self.raw.strip_prefix(query)
            && (rest.is_empty()
                || rest.starts_with('@')
                || rest.starts_with('.')
                || rest.starts_with('-')
                || rest.starts_with('+'))
        {
            return true;
        }
        self.raw.contains(query)
    }

    /// Returns the unversioned `namespace:package/interface` base name if applicable.
    pub fn base_name(&self) -> &str {
        self.raw
            .rsplit_once('@')
            .map_or(self.raw.as_str(), |(left, _)| left)
    }
}

impl fmt::Display for WitInterfaceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.raw)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WitItemKind {
    Func,
    Resource,
    Constructor,
    Method,
    Static,
    Type,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WitItem {
    pub name: String,
    pub kind: WitItemKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WitInterfaceInfo {
    pub id: WitInterfaceId,
    pub direction: WitDirection,
    pub scope: BoundaryScope,
    pub items: Vec<WitItem>,
}

/// Per-module WIT interface association attached to `CoreModuleInfo`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleWitInterface {
    pub id: WitInterfaceId,
    pub direction: WitDirection,
    pub scope: BoundaryScope,
    pub items: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via_canonical_op: Option<String>,
}

/// Explicit mapping record linking a Core module to a WIT interface item (Issue #11).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WitModuleMapping {
    pub module_path: String,
    pub module_index: u32,
    pub interface: WitInterfaceId,
    pub direction: WitDirection,
    pub scope: BoundaryScope,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub core_symbol: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub canonical_op_index: Option<u32>,
}

/// Logical user-module-to-WIT relation traced across adapter/shim layers (Issue #12).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogicalWitRelation {
    pub user_module_path: String,
    pub user_module_index: u32,
    pub direction: WitDirection,
    pub interface_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_name: Option<String>,
    pub via_modules: Vec<String>,
    pub via_roles: Vec<ModuleRole>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_core_import: Option<String>,
}

/// Recursive representation of a WebAssembly Component node.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentNode {
    pub path: String,
    pub index: u32,
    pub offset: usize,
    pub byte_size: usize,
    pub sections: Vec<SectionInfo>,
    pub core_modules: Vec<CoreModuleInfo>,
    pub nested_components: Vec<ComponentNode>,
    pub imports: Vec<ComponentImport>,
    pub exports: Vec<ComponentExport>,
    pub wiring: WiringGraph,
    pub canonical_ops: Vec<CanonicalOpInfo>,
    pub wit_interfaces: Vec<WitInterfaceInfo>,
    pub wit_mappings: Vec<WitModuleMapping>,
    pub logical_wit_relations: Vec<LogicalWitRelation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub producers: Vec<ProducersField>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub declared_target_features: Vec<TargetFeature>,
}

/// Origin of a Core Wasm linear memory (Issue #15).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MemoryOrigin {
    Imported,
    Defined,
}

impl MemoryOrigin {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Imported => "imported",
            Self::Defined => "defined",
        }
    }
}

impl fmt::Display for MemoryOrigin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Detailed entry for a single linear memory in a Core Wasm module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryEntry {
    pub index: u32,
    pub origin: MemoryOrigin,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub import_module: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub import_name: Option<String>,
    #[serde(default)]
    pub exported_names: Vec<String>,
    pub signature: MemorySignature,
}

/// Structured linear memory profile for a Core Wasm module (Issue #15).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryProfile {
    pub count: usize,
    pub memories: Vec<MemoryEntry>,
    pub has_memory32: bool,
    pub has_memory64: bool,
    pub has_shared_memory: bool,
    pub has_multi_memory: bool,
}

/// Category of a recognized low-level ABI symbol (Issue #15).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LowLevelSymbolCategory {
    Stack,
    Allocator,
    IndirectTable,
    Tls,
}

impl LowLevelSymbolCategory {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Stack => "stack",
            Self::Allocator => "allocator",
            Self::IndirectTable => "indirect-table",
            Self::Tls => "tls",
        }
    }
}

impl fmt::Display for LowLevelSymbolCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Direction of a Core Wasm low-level symbol (import vs export).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SymbolDirection {
    Import,
    Export,
}

impl SymbolDirection {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Import => "import",
            Self::Export => "export",
        }
    }
}

impl fmt::Display for SymbolDirection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Recognized low-level stack, TLS, allocator, or indirect table symbol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LowLevelSymbol {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    pub direction: SymbolDirection,
    pub kind: EntityKind,
    pub category: LowLevelSymbolCategory,
    pub signature_display: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<EntitySignature>,
}

/// Stack, TLS, allocator, and indirect function table conventions for a Core Wasm module (Issue #15).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackAllocatorProfile {
    pub symbols: Vec<LowLevelSymbol>,
}

impl StackAllocatorProfile {
    /// Returns all recognized symbol names in deterministic discovery order (deduplicated).
    pub fn all_symbol_names(&self) -> Vec<&str> {
        let mut names = Vec::new();
        for sym in &self.symbols {
            if !names.contains(&sym.name.as_str()) {
                names.push(sym.name.as_str());
            }
        }
        names
    }

    /// Returns recognized symbols matching the given category.
    pub fn symbols_by_category(&self, category: LowLevelSymbolCategory) -> Vec<&LowLevelSymbol> {
        self.symbols
            .iter()
            .filter(|s| s.category == category)
            .collect()
    }
}

/// Execution lifecycle and entry-point profile for a Core Wasm module (Issue #15).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LifecycleProfile {
    pub execution_models: Vec<ExecutionModel>,
    pub has_start_section: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_function: Option<u32>,
    pub has_command_entry: bool,
    pub has_reactor_init: bool,
    pub has_ctors: bool,
    pub has_dtors: bool,
    pub has_thread_start: bool,
    pub has_indirect_function_table: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indirect_table: Option<TableSignature>,
}

/// Structured low-level binary ABI profile for a Core Wasm module (Issue #15).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LowLevelAbiProfile {
    pub memory: MemoryProfile,
    pub stack_allocator: StackAllocatorProfile,
    pub lifecycle: LifecycleProfile,
}

impl LowLevelAbiProfile {
    /// Returns all recognized stack, TLS, allocator, and indirect-table symbol names.
    pub fn all_symbol_names(&self) -> Vec<&str> {
        self.stack_allocator.all_symbol_names()
    }
}
