#!/usr/bin/env python3
"""Generate one image without exposing the provider key in process arguments."""

from __future__ import annotations

import argparse
import base64
import json
from pathlib import Path
import re
import shutil
import subprocess
from tempfile import NamedTemporaryFile


def fail(message: str) -> None:
    raise SystemExit(f"Error: {message}")


def provider_base_url(config_path: Path) -> tuple[str, str]:
    text = config_path.read_text(encoding="utf-8")
    provider_match = re.search(r'^\s*model_provider\s*=\s*"([^"]+)"\s*$', text, re.MULTILINE)
    if not provider_match:
        fail("model_provider not found in config.toml")
    provider = provider_match.group(1)
    table = re.search(
        rf'^\s*\[model_providers\.{re.escape(provider)}\]\s*$(.*?)(?=^\s*\[|\Z)',
        text,
        re.MULTILINE | re.DOTALL,
    )
    if not table:
        fail(f"provider configuration not found: {provider}")
    base_match = re.search(r'^\s*base_url\s*=\s*"([^"]+)"\s*$', table.group(1), re.MULTILINE)
    if not base_match:
        fail(f"base_url not found for provider: {provider}")
    return provider, base_match.group(1).rstrip("/")


def main() -> int:
    parser = argparse.ArgumentParser(description="Generate an image through the configured provider.")
    parser.add_argument("--auth-json", required=True)
    parser.add_argument("--config", default=str(Path.home() / ".codex" / "config.toml"))
    parser.add_argument("--prompt-file", required=True)
    parser.add_argument("--out", required=True)
    parser.add_argument("--model", default="gpt-image-2")
    parser.add_argument("--size", default="1024x1024")
    parser.add_argument("--quality", default="high")
    parser.add_argument("--partial-images", type=int, default=0)
    parser.add_argument("--timeout", type=int, default=300)
    parser.add_argument("--force", action="store_true")
    args = parser.parse_args()

    auth_path = Path(args.auth_json)
    prompt_path = Path(args.prompt_file).resolve()
    output_path = Path(args.out).resolve()
    for required in (auth_path, prompt_path):
        if not required.exists():
            fail(f"required file not found: {required}")
    if output_path.exists() and not args.force:
        fail(f"output already exists: {output_path}")
    if not shutil.which("curl"):
        fail("curl is required")

    key = json.loads(auth_path.read_text(encoding="utf-8")).get("OPENAI_API_KEY")
    if not isinstance(key, str) or not key.strip():
        fail("OPENAI_API_KEY missing from temporary auth file")
    provider, base_url = provider_base_url(Path(args.config))
    endpoint = (
        f"{base_url}/images/generations"
        if base_url.endswith("/v1")
        else f"{base_url}/v1/images/generations"
    )
    body = json.dumps(
        {
            "model": args.model,
            "prompt": prompt_path.read_text(encoding="utf-8"),
            "size": args.size,
            "quality": args.quality,
            "output_format": "png",
            "n": 1,
        },
        ensure_ascii=False,
    ).encode("utf-8")

    print(f"Using provider: {provider}")
    print("Mode: secure synchronous image generation")
    payload_path: Path | None = None
    try:
        with NamedTemporaryFile(prefix="shiyong-image-payload-", suffix=".json", delete=False) as payload_file:
            payload_file.write(body)
            payload_path = Path(payload_file.name)
        config = "\n".join(
            [
                "silent",
                "show-error",
                "fail-with-body",
                f"max-time = {args.timeout}",
                f'url = "{endpoint}"',
                'request = "POST"',
                f'header = "Authorization: Bearer {key.strip()}"',
                'header = "Content-Type: application/json"',
                'header = "Accept: application/json"',
                f'data-binary = "@{payload_path.as_posix()}"',
            ]
        )
        result = subprocess.run(
            ["curl", "--config", "-"],
            input=config,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
    finally:
        key = None
        if payload_path is not None:
            payload_path.unlink(missing_ok=True)
    if result.returncode != 0:
        preview = result.stdout[:500] or result.stderr[:500]
        fail(f"provider request failed with curl exit {result.returncode}: {preview}")

    payload = json.loads(result.stdout)
    items = payload.get("data")
    encoded = items[0].get("b64_json") if isinstance(items, list) and items else None
    if not isinstance(encoded, str) or not encoded:
        fail("provider response did not include data[0].b64_json")
    decoded = base64.b64decode(encoded)
    if not decoded.startswith(b"\x89PNG\r\n\x1a\n"):
        fail("provider result is not a valid PNG payload")
    output_path.parent.mkdir(parents=True, exist_ok=True)
    output_path.write_bytes(decoded)
    print(f"Image generated: {output_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
