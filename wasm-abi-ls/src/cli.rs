use std::io::IsTerminal;
use std::path::PathBuf;

use clap::{Parser, ValueEnum};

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
}

/// Supported CLI output formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    Text,
    Json,
}

/// ANSI color selection mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ColorChoice {
    Auto,
    Always,
    Never,
}

impl ColorChoice {
    /// Resolves whether ANSI colors should be emitted for stdout.
    pub fn should_colorize(self) -> bool {
        let is_tty = std::io::stdout().is_terminal();
        let no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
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
    fn parses_phase1_and_phase2_flags() {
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
    }
}
