#!/usr/bin/env python3
"""Reproducible builder and verifier for wasm-abi-ls test fixtures."""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parents[2]
CASES_DIR = REPO_ROOT / "fixtures" / "cases"
SCHEMA_PATH = REPO_ROOT / "fixtures" / "schema" / "expected.schema.json"
OUT_DIR = REPO_ROOT / ".tmp" / "fixtures"

REQUIRED_TOP_KEYS = {
    "schema_version",
    "id",
    "phase",
    "issues",
    "description",
    "build",
    "valid_wasm",
    "expect",
}
VALID_BUILD_KINDS = {
    "wat-core",
    "wat-component",
    "rust-core",
    "rust-component",
    "wac-plug",
    "raw-bytes",
    "truncated-component",
}
VALID_INPUT_KINDS = {"core-module", "component", "invalid"}
VALID_DIAG_CODES = {
    "ABI001",
    "ABI002",
    "ABI003",
    "WASI001",
    "MEM001",
    "MEM002",
    "FEAT001",
    "ADAPT001",
    "ADAPT002",
}
VALID_SEVERITIES = {"error", "warning", "info"}
VALID_PREFIXES = {"+", "-", "="}


def encode_uleb128(value: int) -> bytes:
    if value < 0:
        raise ValueError("ULEB128 requires non-negative integer")
    out = bytearray()
    while True:
        byte = value & 0x7F
        value >>= 7
        if value:
            out.append(byte | 0x80)
        else:
            out.append(byte)
            return bytes(out)


def decode_uleb128(data: bytes, offset: int) -> tuple[int, int]:
    result = 0
    shift = 0
    while True:
        if offset >= len(data):
            raise ValueError("Unexpected EOF while decoding ULEB128")
        byte = data[offset]
        offset += 1
        result |= (byte & 0x7F) << shift
        if (byte & 0x80) == 0:
            return result, offset
        shift += 7


def encode_custom_section(name: str, payload: bytes) -> bytes:
    name_bytes = name.encode("utf-8")
    content = encode_uleb128(len(name_bytes)) + name_bytes + payload
    return b"\x00" + encode_uleb128(len(content)) + content


def encode_target_features_section(features: list[dict[str, str]]) -> bytes:
    payload = bytearray(encode_uleb128(len(features)))
    for feat in features:
        prefix = feat["prefix"]
        name = feat["name"]
        if prefix not in VALID_PREFIXES:
            raise ValueError(f"Invalid target_features prefix: {prefix!r}")
        name_bytes = name.encode("ascii")
        payload.append(ord(prefix))
        payload.extend(encode_uleb128(len(name_bytes)))
        payload.extend(name_bytes)
    return encode_custom_section("target_features", bytes(payload))


def encode_producers_section(entries: list[dict[str, str]]) -> bytes:
    by_field: dict[str, list[tuple[str, str]]] = {}
    for entry in entries:
        by_field.setdefault(entry["field"], []).append((entry["name"], entry["version"]))
    payload = bytearray(encode_uleb128(len(by_field)))
    for field, items in by_field.items():
        fb = field.encode("utf-8")
        payload.extend(encode_uleb128(len(fb)))
        payload.extend(fb)
        payload.extend(encode_uleb128(len(items)))
        for name, version in items:
            nb = name.encode("utf-8")
            vb = version.encode("utf-8")
            payload.extend(encode_uleb128(len(nb)))
            payload.extend(nb)
            payload.extend(encode_uleb128(len(vb)))
            payload.extend(vb)
    return encode_custom_section("producers", bytes(payload))


def patch_component_core_modules(
    component_bytes: bytes, patches: list[dict[str, Any]]
) -> bytes:
    """Append custom sections to specific core module sections inside a Component binary."""
    if component_bytes[:8] != b"\x00asm\x0d\x00\x01\x00":
        raise ValueError("Expected Wasm Component header")
    patch_map = {p["core_module_index"]: p for p in patches}
    out = bytearray(component_bytes[:8])
    offset = 8
    core_idx = 0
    matched: set[int] = set()

    while offset < len(component_bytes):
        sec_id = component_bytes[offset]
        offset += 1
        sec_len, payload_start = decode_uleb128(component_bytes, offset)
        payload_end = payload_start + sec_len
        if payload_end > len(component_bytes):
            raise ValueError("Truncated component section")
        payload = component_bytes[payload_start:payload_end]
        offset = payload_end

        if sec_id == 1:
            if core_idx in patch_map:
                matched.add(core_idx)
                patch = patch_map[core_idx]
                extra = bytearray()
                if patch.get("producers"):
                    extra.extend(encode_producers_section(patch["producers"]))
                if patch.get("target_features"):
                    extra.extend(encode_target_features_section(patch["target_features"]))
                payload = payload + bytes(extra)
            core_idx += 1

        out.append(sec_id)
        out.extend(encode_uleb128(len(payload)))
        out.extend(payload)

    missing = set(patch_map.keys()) - matched
    if missing:
        raise ValueError(f"Core module indices not found for patching: {sorted(missing)}")
    return bytes(out)


def run_cmd(cmd: list[str], cwd: Path | None = None, env: dict[str, str] | None = None) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        cmd,
        cwd=str(cwd) if cwd else None,
        env=env,
        capture_output=True,
        text=True,
    )


def apply_metadata(wasm_path: Path, build: dict[str, Any]) -> None:
    producers = build.get("producers")
    if producers:
        cmd = ["wasm-tools", "metadata", "add"]
        for entry in producers:
            field = entry["field"]
            pair = f"{entry['name']}={entry['version']}"
            if field == "language":
                cmd.extend(["--language", pair])
            elif field == "processed-by":
                cmd.extend(["--processed-by", pair])
            elif field == "sdk":
                cmd.extend(["--sdk", pair])
            else:
                raise ValueError(f"Unsupported producers field for metadata add: {field}")
        tmp_path = wasm_path.with_suffix(".meta.wasm")
        cmd.extend([str(wasm_path), "-o", str(tmp_path)])
        proc = run_cmd(cmd)
        if proc.returncode != 0:
            raise RuntimeError(f"wasm-tools metadata add failed: {proc.stderr.strip()}")
        tmp_path.replace(wasm_path)

    target_features = build.get("target_features")
    if target_features:
        data = wasm_path.read_bytes()
        data += encode_target_features_section(target_features)
        wasm_path.write_bytes(data)

    module_patches = build.get("module_patches")
    if module_patches:
        data = wasm_path.read_bytes()
        patched = patch_component_core_modules(data, module_patches)
        wasm_path.write_bytes(patched)

    if build.get("strip_all"):
        tmp_path = wasm_path.with_suffix(".stripped.wasm")
        proc = run_cmd(["wasm-tools", "strip", "--all", str(wasm_path), "-o", str(tmp_path)])
        if proc.returncode != 0:
            raise RuntimeError(f"wasm-tools strip failed: {proc.stderr.strip()}")
        tmp_path.replace(wasm_path)


def build_case(case_dir: Path, spec: dict[str, Any]) -> Path:
    build = spec["build"]
    kind = build["kind"]
    out_case_dir = OUT_DIR / spec["id"]
    out_case_dir.mkdir(parents=True, exist_ok=True)
    out_path = out_case_dir / build["output"]

    if kind in ("wat-core", "wat-component"):
        src = case_dir / build["source"]
        proc = run_cmd(["wasm-tools", "parse", str(src), "-o", str(out_path)])
        if proc.returncode != 0:
            raise RuntimeError(f"wasm-tools parse failed for {spec['id']}: {proc.stderr.strip()}")
        apply_metadata(out_path, build)
        return out_path

    if kind in ("rust-core", "rust-component"):
        src = case_dir / build["source"]
        target = build["target"]
        cmd = ["rustc", "--target", target, "-O", str(src), "-o", str(out_path)]
        for flag in build.get("rustflags", []):
            cmd.extend(["-C", flag])
        proc = run_cmd(cmd)
        if proc.returncode != 0:
            raise RuntimeError(f"rustc failed for {spec['id']}: {proc.stderr.strip()}")
        return out_path

    if kind == "wac-plug":
        plug_src = case_dir / build["plug"]
        socket_src = case_dir / build["socket"]
        plug_wasm = out_case_dir / "plug.wasm"
        socket_wasm = out_case_dir / "socket.wasm"
        for src, dst in ((plug_src, plug_wasm), (socket_src, socket_wasm)):
            proc = run_cmd(["wasm-tools", "parse", str(src), "-o", str(dst)])
            if proc.returncode != 0:
                raise RuntimeError(f"wasm-tools parse failed for {src.name}: {proc.stderr.strip()}")
        proc = run_cmd([
            "wac",
            "plug",
            "--plug",
            str(plug_wasm),
            str(socket_wasm),
            "-o",
            str(out_path),
        ])
        if proc.returncode != 0:
            raise RuntimeError(f"wac plug failed for {spec['id']}: {proc.stderr.strip()}")
        return out_path

    if kind == "raw-bytes":
        src = case_dir / build["source"]
        out_path.write_bytes(src.read_bytes())
        return out_path

    if kind == "truncated-component":
        src = case_dir / build["source"]
        full_wasm = out_case_dir / "full.wasm"
        proc = run_cmd(["wasm-tools", "parse", str(src), "-o", str(full_wasm)])
        if proc.returncode != 0:
            raise RuntimeError(f"wasm-tools parse failed for {spec['id']}: {proc.stderr.strip()}")
        full_bytes = full_wasm.read_bytes()
        trunc = build.get("truncate_bytes", max(9, len(full_bytes) // 2))
        if trunc >= len(full_bytes):
            raise ValueError(f"truncate_bytes {trunc} >= binary length {len(full_bytes)}")
        out_path.write_bytes(full_bytes[:trunc])
        return out_path

    raise ValueError(f"Unknown build kind: {kind}")


def validate_expected_json(case_dir: Path, spec: dict[str, Any]) -> list[str]:
    errs: list[str] = []
    missing = REQUIRED_TOP_KEYS - set(spec.keys())
    if missing:
        errs.append(f"missing top-level keys: {sorted(missing)}")
    if spec.get("schema_version") != "1.0":
        errs.append(f"invalid schema_version: {spec.get('schema_version')!r}")
    if spec.get("id") != case_dir.name:
        errs.append(f"id {spec.get('id')!r} does not match directory {case_dir.name!r}")
    phase = spec.get("phase")
    if not isinstance(phase, list) or not phase or not all(p in (1, 2, 3) for p in phase):
        errs.append("phase must be a non-empty list of 1, 2, or 3")
    issues = spec.get("issues")
    if not isinstance(issues, list) or not issues or not all(isinstance(i, int) and i >= 1 for i in issues):
        errs.append("issues must be a non-empty list of positive integers")
    build = spec.get("build", {})
    if build.get("kind") not in VALID_BUILD_KINDS:
        errs.append(f"invalid build.kind: {build.get('kind')!r}")
    expect = spec.get("expect", {})
    if expect.get("input_kind") not in VALID_INPUT_KINDS:
        errs.append(f"invalid expect.input_kind: {expect.get('input_kind')!r}")
    if not spec.get("valid_wasm") and expect.get("input_kind") != "invalid":
        errs.append("valid_wasm=false requires expect.input_kind='invalid'")
    for diag in expect.get("diagnostics_include", []):
        if diag.get("code") not in VALID_DIAG_CODES:
            errs.append(f"invalid diagnostic code: {diag.get('code')!r}")
        if diag.get("severity") not in VALID_SEVERITIES:
            errs.append(f"invalid diagnostic severity: {diag.get('severity')!r}")
    if expect.get("diagnostics_none") and expect.get("diagnostics_include"):
        errs.append("diagnostics_none=true conflicts with diagnostics_include")
    return errs


def verify_schema_file() -> None:
    schema = json.loads(SCHEMA_PATH.read_text(encoding="utf-8"))
    if schema.get("$schema") is None or "properties" not in schema:
        raise RuntimeError("Invalid expected.schema.json")


def main() -> int:
    parser = argparse.ArgumentParser(description="Build and verify wasm-abi-ls fixtures.")
    parser.add_argument(
        "--verify",
        action="store_true",
        help="Run wasm-tools validate and expected.json checks on every fixture.",
    )
    parser.add_argument(
        "--only",
        action="append",
        help="Only build specified fixture id(s).",
    )
    args = parser.parse_args()

    verify_schema_file()

    case_dirs = sorted(p for p in CASES_DIR.iterdir() if p.is_dir())
    if args.only:
        wanted = set(args.only)
        case_dirs = [p for p in case_dirs if p.name in wanted]
        if not case_dirs:
            print(f"No matching fixture cases for {sorted(wanted)}", file=sys.stderr)
            return 1

    failures = 0
    for case_dir in case_dirs:
        expected_path = case_dir / "expected.json"
        if not expected_path.exists():
            print(f"[FAIL] {case_dir.name}: missing expected.json", file=sys.stderr)
            failures += 1
            continue
        spec = json.loads(expected_path.read_text(encoding="utf-8"))
        spec_errs = validate_expected_json(case_dir, spec)
        if spec_errs:
            print(f"[FAIL] {case_dir.name}: expected.json errors: {spec_errs}", file=sys.stderr)
            failures += 1
            continue
        try:
            out_path = build_case(case_dir, spec)
        except Exception as exc:
            print(f"[FAIL] {case_dir.name}: build error: {exc}", file=sys.stderr)
            failures += 1
            continue

        size = out_path.stat().st_size
        if args.verify:
            proc = run_cmd(["wasm-tools", "validate", "--features", "all", str(out_path)])
            is_valid = proc.returncode == 0
            if spec["valid_wasm"] and not is_valid:
                print(
                    f"[FAIL] {case_dir.name}: expected valid Wasm, got error: {proc.stderr.strip()}",
                    file=sys.stderr,
                )
                failures += 1
                continue
            if not spec["valid_wasm"] and is_valid:
                print(
                    f"[FAIL] {case_dir.name}: expected invalid Wasm, but validate succeeded",
                    file=sys.stderr,
                )
                failures += 1
                continue
            status = "valid" if is_valid else "invalid-ok"
            print(f"[OK] {case_dir.name} ({spec['build']['kind']}, {size} bytes, {status})")
        else:
            print(f"[BUILT] {case_dir.name} ({spec['build']['kind']}, {size} bytes)")

    if failures:
        print(f"\nCompleted with {failures} failure(s).", file=sys.stderr)
        return 1
    print(f"\nAll {len(case_dirs)} fixture(s) succeeded.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
