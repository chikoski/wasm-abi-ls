use std::ffi::OsStr;
use std::io::IsTerminal;
use std::path::PathBuf;

use clap::{Parser, ValueEnum};
use wasm_abi_core::AbiProfile;

/// Inspect WebAssembly Core module and Component Model ABI structures.
#[derive(Debug, Clone, Parser)]
#[command(name = "wasm-abi-ls", version, about)]
pub struct Cli {
    /// Path to the WebAssembly Core module or Component binary.
    pub input: PathBuf,

    /// Output format.
    #[arg(long, value_enum, default_value_t = OutputFormat::Text)]
    pub format: OutputFormat,

    /// Expand all import and export typed signatures, ABI evidence, and detailed options.
    #[arg(short, long)]
    pub verbose: bool,

    /// Filter by module index (e.g. `0`), path (e.g. `component[0]/module[1]`), or module name.
    #[arg(long = "module", value_name = "SELECTOR")]
    pub module: Option<String>,

    /// Control ANSI color output (`auto` disables color on non-TTY or when `NO_COLOR` is set).
    #[arg(long, value_enum, default_value_t = ColorChoice::Auto)]
    pub color: ColorChoice,

    /// Hide/collapse shim and trampoline modules.
    #[arg(long)]
    pub hide_shims: bool,

    /// Hide/collapse WASI Preview 1 adapter modules.
    #[arg(long)]
    pub hide_adapters: bool,

    /// Expand inter-module wiring sources and destinations.
    #[arg(long)]
    pub wiring: bool,

    /// Filter to modules associated with a matching WIT/WASI interface name (prefix or substring).
    #[arg(long = "interface", value_name = "NAME")]
    pub interface: Option<String>,

    /// Diagnostic-focused display mode (header, active filters, and diagnostics section).
    #[arg(long)]
    pub diagnostics: bool,

    /// Restrict diagnostics to `warning` and `error` severities (excluding `info`).
    #[arg(long)]
    pub only_warnings: bool,

    /// Filter modules to only those matching the specified ABI profile.
    #[arg(long = "abi", value_enum, value_name = "PROFILE")]
    pub abi: Option<AbiProfileArg>,

    /// Show section summary (section names, byte sizes, and totals) without requiring `--verbose`.
    #[arg(long)]
    pub section_summary: bool,
}

/// Supported CLI output formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    Text,
    Json,
}

/// Supported ABI profile values for `--abi <PROFILE>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum AbiProfileArg {
    #[value(name = "wasi-preview1")]
    WasiPreview1,
    #[value(name = "emscripten")]
    Emscripten,
    #[value(name = "wasm-bindgen")]
    WasmBindgen,
    #[value(name = "canonical-abi")]
    CanonicalAbi,
    #[value(name = "custom-core")]
    CustomCore,
}

impl From<AbiProfileArg> for AbiProfile {
    fn from(arg: AbiProfileArg) -> Self {
        match arg {
            AbiProfileArg::WasiPreview1 => Self::WasiPreview1,
            AbiProfileArg::Emscripten => Self::Emscripten,
            AbiProfileArg::WasmBindgen => Self::WasmBindgen,
            AbiProfileArg::CanonicalAbi => Self::CanonicalAbi,
            AbiProfileArg::CustomCore => Self::CustomCore,
        }
    }
}

/// ANSI color selection mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ColorChoice {
    Auto,
    Always,
    Never,
}

/// Returns true when the `NO_COLOR` environment variable disables color output.
///
/// Follows the `no-color.org` specification: any present, non-empty `NO_COLOR`
/// value disables color, while an unset or empty `NO_COLOR=""` value does not.
pub fn is_no_color_env(value: Option<&OsStr>) -> bool {
    value.is_some_and(|v| !v.is_empty())
}

impl ColorChoice {
    /// Resolves whether ANSI colors should be emitted for stdout.
    pub fn should_colorize(self) -> bool {
        let is_tty = std::io::stdout().is_terminal();
        let no_color = is_no_color_env(std::env::var_os("NO_COLOR").as_deref());
        self.resolve(is_tty, no_color)
    }

    /// Pure color resolution helper for deterministic unit testing.
    pub fn resolve(self, is_tty: bool, no_color: bool) -> bool {
        match self {
            Self::Always => true,
            Self::Never => false,
            Self::Auto => is_tty && !no_color,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_resolution_respects_mode_tty_and_no_color() {
        assert!(ColorChoice::Always.resolve(false, true));
        assert!(!ColorChoice::Never.resolve(true, false));
        assert!(ColorChoice::Auto.resolve(true, false));
        assert!(!ColorChoice::Auto.resolve(false, false));
        assert!(!ColorChoice::Auto.resolve(true, true));
        assert!(!ColorChoice::Auto.resolve(false, true));
    }

    #[test]
    fn no_color_env_follows_no_color_org_semantics() {
        assert!(!is_no_color_env(None));
        assert!(!is_no_color_env(Some(OsStr::new(""))));
        assert!(is_no_color_env(Some(OsStr::new("1"))));
        assert!(is_no_color_env(Some(OsStr::new("0"))));
        assert!(is_no_color_env(Some(OsStr::new("true"))));
    }

    #[test]
    fn parses_phase1_phase2_and_phase3_flags() {
        let cli = Cli::try_parse_from([
            "wasm-abi-ls",
            "example.wasm",
            "--format",
            "json",
            "-v",
            "--module",
            "module[1]",
            "--color",
            "never",
            "--hide-shims",
            "--hide-adapters",
            "--wiring",
            "--interface",
            "wasi:cli/stdout",
            "--diagnostics",
            "--only-warnings",
            "--abi",
            "wasi-preview1",
            "--section-summary",
        ])
        .expect("CLI flags should parse");

        assert_eq!(cli.input, PathBuf::from("example.wasm"));
        assert_eq!(cli.format, OutputFormat::Json);
        assert!(cli.verbose);
        assert_eq!(cli.module.as_deref(), Some("module[1]"));
        assert_eq!(cli.color, ColorChoice::Never);
        assert!(cli.hide_shims);
        assert!(cli.hide_adapters);
        assert!(cli.wiring);
        assert_eq!(cli.interface.as_deref(), Some("wasi:cli/stdout"));
        assert!(cli.diagnostics);
        assert!(cli.only_warnings);
        assert_eq!(cli.abi, Some(AbiProfileArg::WasiPreview1));
        assert_eq!(
            cli.abi.map(AbiProfile::from),
            Some(AbiProfile::WasiPreview1)
        );
        assert!(cli.section_summary);
    }

    #[test]
    fn parses_all_abi_profile_values_and_rejects_unknown() {
        let pairs = [
            ("wasi-preview1", AbiProfile::WasiPreview1),
            ("emscripten", AbiProfile::Emscripten),
            ("wasm-bindgen", AbiProfile::WasmBindgen),
            ("canonical-abi", AbiProfile::CanonicalAbi),
            ("custom-core", AbiProfile::CustomCore),
        ];
        for (raw, expected) in pairs {
            let cli = Cli::try_parse_from(["wasm-abi-ls", "x.wasm", "--abi", raw])
                .unwrap_or_else(|e| panic!("--abi {raw} should parse: {e}"));
            assert_eq!(cli.abi.map(AbiProfile::from), Some(expected));
        }

        let err = Cli::try_parse_from(["wasm-abi-ls", "x.wasm", "--abi", "nonexistent"])
            .expect_err("unknown ABI profile must fail argument parsing");
        assert_eq!(err.kind(), clap::error::ErrorKind::InvalidValue);
    }
}
