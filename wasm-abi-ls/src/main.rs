mod cli;
mod filter;
mod render_json;
mod render_text;

use std::io::Write;
use std::process::ExitCode;

use clap::Parser;
use wasm_abi_core::analyze_file;
use wasm_abi_core::error::AbiError;

use crate::cli::{Cli, OutputFormat};
use crate::filter::{FilterOptions, apply_filters};
use crate::render_json::{JsonRenderOptions, render_json};
use crate::render_text::{TextRenderOptions, render_text};

/// Distinct non-zero exit codes (leaving `2` reserved for `clap` usage errors).
const EXIT_IO_ERROR: u8 = 1;
const EXIT_PARSE_ERROR: u8 = 3;
const EXIT_NO_MATCH: u8 = 4;

fn main() -> ExitCode {
    let cli = Cli::parse();
    run(cli)
}

fn run(cli: Cli) -> ExitCode {
    let report = match analyze_file(&cli.input) {
        Ok(report) => report,
        Err(err) => return handle_abi_error(&err),
    };

    let filter_opts = FilterOptions {
        module: cli.module,
        interface: cli.interface,
        abi: cli.abi.map(Into::into),
        hide_shims: cli.hide_shims,
        hide_adapters: cli.hide_adapters,
        only_warnings: cli.only_warnings,
    };

    let filtered = match apply_filters(&report, &filter_opts) {
        Ok(filtered) => filtered,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(EXIT_NO_MATCH);
        }
    };

    let output = match cli.format {
        OutputFormat::Text => render_text(
            &filtered,
            TextRenderOptions {
                verbose: cli.verbose,
                wiring: cli.wiring,
                color: cli.color.should_colorize(),
                diagnostics_only: cli.diagnostics,
                section_summary: cli.section_summary,
            },
        ),
        OutputFormat::Json => match render_json(
            &filtered,
            JsonRenderOptions {
                diagnostics_only: cli.diagnostics,
            },
        ) {
            Ok(mut json) => {
                json.push('\n');
                json
            }
            Err(err) => {
                eprintln!("error: failed to serialize JSON output: {err}");
                return ExitCode::from(EXIT_IO_ERROR);
            }
        },
    };

    let mut stdout = std::io::stdout().lock();
    if let Err(err) = stdout.write_all(output.as_bytes())
        && err.kind() != std::io::ErrorKind::BrokenPipe
    {
        eprintln!("error: failed to write output: {err}");
        return ExitCode::from(EXIT_IO_ERROR);
    }

    ExitCode::SUCCESS
}

fn handle_abi_error(err: &AbiError) -> ExitCode {
    if err.is_io() {
        eprintln!("error [io]: {err}");
        ExitCode::from(EXIT_IO_ERROR)
    } else if let Some(kind) = err.parse_error_kind() {
        eprintln!("error [{kind}]: {err}");
        ExitCode::from(EXIT_PARSE_ERROR)
    } else {
        eprintln!("error: {err}");
        ExitCode::from(EXIT_PARSE_ERROR)
    }
}
