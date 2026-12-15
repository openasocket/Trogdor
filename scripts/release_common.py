#!/usr/bin/env python3
"""Shared release-archive rules for the Linux and Windows bundlers.

Checksum lines match ``src/updater.rs`` (``SUMS_NAME``, ``safe_asset_name``,
``split_sums_line``): 64 hex digits, two spaces, then the asset basename.
``bundle-macos.py`` keeps its own copy of the same rules.
"""

from __future__ import annotations

import base64
import hashlib
import json
import os
import pathlib
import re
import secrets
import shutil
import subprocess
import tarfile
import tempfile
try:
    import tomllib  # Python 3.11+ stdlib
except ModuleNotFoundError:  # pragma: no cover - Xcode /usr/bin/python3 3.9 fallback
    try:
        import tomli as tomllib  # type: ignore[no-redef]
    except ModuleNotFoundError:
        tomllib = None  # type: ignore[assignment]
import zipfile
from contextlib import contextmanager
from typing import Iterator


SUMS_NAME = "SHA256SUMS"
SUMS_SIG_NAME = "SHA256SUMS.sig"
DEFAULT_RELEASE_SIGNING_KID = "trogdor-release-2026-01"
UPDATER_MAX_ARCHIVE_BYTES = 128 * 1024 * 1024
UPDATER_MAX_ENTRY_BYTES = 256 * 1024 * 1024
UPDATER_MAX_UNCOMPRESSED_BYTES = 512 * 1024 * 1024
UPDATER_MAX_TAR_ENTRIES = 4096
UPDATER_MAX_PATH_COMPONENTS = 16
UPDATER_MAX_SUMS_BYTES = 256 * 1024
UPDATER_MAX_SUMS_SIG_BYTES = 16 * 1024
_FILE_ATTRIBUTE_REPARSE_POINT = 0x0400
_PKCS8_ED25519_PREFIX = bytes.fromhex("302e020100300506032b657004220420")
_SPKI_ED25519_PREFIX = bytes.fromhex("302a300506032b6570032100")


def is_link(path: pathlib.Path) -> bool:
    """Return True for POSIX symlinks and Windows symlinks or NTFS junctions."""
    if path.is_symlink():
        return True
    is_junction = getattr(os.path, "isjunction", None)
    if callable(is_junction):
        try:
            if is_junction(path):
                return True
        except OSError:
            pass
    try:
        st = os.lstat(path)
    except OSError:
        return False
    file_attrs = getattr(st, "st_file_attributes", 0)
    return bool(file_attrs & _FILE_ATTRIBUTE_REPARSE_POINT)


def asset_name_ok(name: str) -> bool:
    """Same rules as ``safe_asset_name`` in src/updater.rs."""
    if not name or len(name) > 128:
        return False
    if name.startswith(".") or name.endswith(".") or ".." in name:
        return False
    return all(c.isascii() and (c.isalnum() or c in "._-") for c in name)


def require_asset_name(name: str, kind: str) -> None:
    if asset_name_ok(name):
        return
    raise RuntimeError(
        f"{kind} filename {name!r} is not a safe release asset name. "
        "Use ASCII letters, digits, '.', '_' and '-' only "
        "(no spaces, no '..', and do not start or end with '.')."
    )


def _strip_toml_comment(line: str) -> str:
    in_quote: str | None = None
    escaped = False
    for idx, ch in enumerate(line):
        if escaped:
            escaped = False
            continue
        if in_quote == '"' and ch == "\\":
            escaped = True
            continue
        if in_quote is None:
            if ch in ('"', "'"):
                in_quote = ch
            elif ch == "#":
                return line[:idx]
        elif ch == in_quote:
            in_quote = None
    if in_quote is not None:
        raise ValueError("Unclosed string literal in Cargo.toml.")
    return line


def _parse_cargo_package_version_fallback(text: str) -> str:
    section: str | None = None
    found_package = False
    version: str | None = None
    array_depth = 0
    for raw_line in text.splitlines():
        cleaned = _strip_toml_comment(raw_line).strip()
        if not cleaned:
            continue
        if array_depth > 0:
            in_q: str | None = None
            esc = False
            for ch in cleaned:
                if esc:
                    esc = False
                    continue
                if in_q == '"' and ch == "\\":
                    esc = True
                    continue
                if in_q is None:
                    if ch in ('"', "'"):
                        in_q = ch
                    elif ch == "[":
                        array_depth += 1
                    elif ch == "]":
                        array_depth = max(0, array_depth - 1)
                elif ch == in_q:
                    in_q = None
            continue
        if cleaned.startswith("["):
            if cleaned.startswith("[[") and cleaned.endswith("]]"):
                section = cleaned[2:-2].strip()
                if not section:
                    raise ValueError("Empty TOML array table header.")
                continue
            if not cleaned.endswith("]"):
                raise ValueError(f"Malformed TOML table header: {cleaned}")
            section = cleaned[1:-1].strip()
            if not section:
                raise ValueError("Empty TOML table header.")
            if section == "package":
                if found_package:
                    raise ValueError("Duplicate [package] section in Cargo.toml.")
                found_package = True
            continue
        if "=" not in cleaned:
            raise ValueError(f"Malformed TOML statement: {cleaned}")
        key, raw_val = cleaned.split("=", 1)
        in_q = None
        esc = False
        for ch in raw_val:
            if esc:
                esc = False
                continue
            if in_q == '"' and ch == "\\":
                esc = True
                continue
            if in_q is None:
                if ch in ('"', "'"):
                    in_q = ch
                elif ch == "[":
                    array_depth += 1
                elif ch == "]":
                    array_depth = max(0, array_depth - 1)
            elif ch == in_q:
                in_q = None
        if section != "package" or key.strip() != "version":
            continue
        if version is not None:
            raise ValueError("Duplicate version key in [package].")
        val = raw_val.strip()
        if len(val) >= 2 and val[0] == val[-1] and val[0] in ('"', "'"):
            version = val[1:-1]
        else:
            raise ValueError("[package].version must be a string.")
    if array_depth != 0:
        raise ValueError("Unclosed TOML array in Cargo.toml.")
    if not found_package or not isinstance(version, str) or not version or version.strip() != version:
        raise ValueError("Cargo.toml is missing a valid [package].version string.")
    return version


def cargo_version(repo_root: pathlib.Path) -> str:
    cargo_toml = repo_root / "Cargo.toml"
    if is_link(cargo_toml) or not cargo_toml.is_file():
        raise RuntimeError(f"Cargo.toml must be a regular non-symlink file: {cargo_toml}")
    try:
        raw_text = cargo_toml.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as exc:
        raise RuntimeError(f"Could not read Cargo.toml at {cargo_toml}") from exc
    if tomllib is not None:
        try:
            doc = tomllib.loads(raw_text)
        except Exception as exc:
            raise RuntimeError(f"Could not parse Cargo.toml at {cargo_toml}") from exc
        package = doc.get("package")
        if not isinstance(package, dict):
            raise RuntimeError("Cargo.toml is missing a [package] table.")
        version = package.get("version")
        if not isinstance(version, str) or not version or version.strip() != version:
            raise RuntimeError("Cargo.toml [package].version must be a non-empty string.")
        return version
    try:
        return _parse_cargo_package_version_fallback(raw_text)
    except ValueError as exc:
        raise RuntimeError(str(exc)) from exc


def homebrew_cask_version(repo_root: pathlib.Path) -> str:
    cask_path = repo_root / "packaging" / "homebrew" / "trogdor.rb"
    if is_link(cask_path) or not cask_path.is_file():
        raise RuntimeError(f"Homebrew Cask must be a regular non-symlink file: {cask_path}")
    text = cask_path.read_text(encoding="utf-8")
    matches = re.findall(r'^\s*version\s+"([^"]+)"\s*$', text, re.MULTILINE)
    if len(matches) != 1 or not matches[0]:
        raise RuntimeError("Homebrew Cask must declare exactly one version \"X.Y.Z\" line.")
    return matches[0]


def verify_homebrew_version_sync(repo_root: pathlib.Path) -> str:
    """Assert packaging/homebrew/trogdor.rb matches Cargo.toml [package].version."""
    cargo_ver = cargo_version(repo_root)
    cask_ver = homebrew_cask_version(repo_root)
    expected_cask = cargo_ver.split("-rc.", 1)[0] if "-rc." in cargo_ver else cargo_ver
    if cask_ver != expected_cask:
        raise RuntimeError(
            f"Homebrew Cask version {cask_ver!r} in packaging/homebrew/trogdor.rb "
            f"is out of sync with Cargo.toml version {cargo_ver!r}."
        )
    return cask_ver


def release_plan(repo_root: pathlib.Path, ref_type: str, ref_name: str, dry_run: bool) -> dict[str, str]:
    """Validate the version/tag before running expensive builds or using secrets."""
    version = cargo_version(repo_root)
    number = r"(?:0|[1-9][0-9]*)"
    match = re.fullmatch(rf"({number})\.({number})\.({number})(?:-rc\.([1-9][0-9]*))?", version)
    if not match or len(version) > 64 or any(int(n) > 2**64 - 1 for n in match.groups() if n):
        raise RuntimeError("Release version must be X.Y.Z or X.Y.Z-rc.N (N starts at 1).")
    lock_path = repo_root / "Cargo.lock"
    if is_link(lock_path) or not lock_path.is_file():
        raise RuntimeError("Cargo.lock must be a regular non-symlink file.")
    lock = lock_path.read_text(encoding="utf-8")
    if not re.search(r'\[\[package\]\]\nname = "trogdor"\nversion = "' + re.escape(version) + r'"\n', lock):
        raise RuntimeError("Cargo.lock must match the Cargo.toml package version.")
    prerelease = bool(match.group(4))
    cask_file = repo_root / "packaging" / "homebrew" / "trogdor.rb"
    if not prerelease and (cask_file.exists() or is_link(cask_file)):
        verify_homebrew_version_sync(repo_root)
    if ref_type == "tag":
        if ref_name != f"v{version}":
            raise RuntimeError("Release tag must exactly match Cargo.toml: v" + version)
    elif not dry_run:
        raise RuntimeError("Publishing requires a matching version tag. Use dry_run for branch builds.")
    if not dry_run and not prerelease:
        result = subprocess.run(["git", "merge-base", "--is-ancestor", "HEAD", "origin/main"], cwd=repo_root, capture_output=True)
        if result.returncode:
            raise RuntimeError("Stable releases must point to a commit on origin/main.")
    return {"version": version, "prerelease": str(prerelease).lower(), "dry_run": str(dry_run).lower()}


def safe_key_id(kid: str) -> bool:
    if not kid or len(kid) > 64 or kid.startswith(".") or kid.endswith("."):
        return False
    return all(c.isascii() and (c.isalnum() or c in "._-") for c in kid)


def parse_release_signing_key(
    raw: str,
    default_kid: str = DEFAULT_RELEASE_SIGNING_KID,
) -> tuple[str, bytes]:
    """Parse ``[<kid>:]<base64-or-hex-32-byte-seed>`` without leaking key material in errors."""
    trimmed = raw.strip() if isinstance(raw, str) else ""
    if not trimmed:
        raise RuntimeError("TROGDOR_RELEASE_SIGNING_KEY is empty.")
    if ":" in trimmed:
        kid_part, key_part = trimmed.split(":", 1)
        kid = kid_part.strip()
        key_text = key_part.strip()
    else:
        kid = default_kid
        key_text = trimmed
    if not safe_key_id(kid):
        raise RuntimeError("Release signing key ID is invalid.")
    if not key_text:
        raise RuntimeError("TROGDOR_RELEASE_SIGNING_KEY is missing Ed25519 seed bytes.")
    if len(key_text) == 64 and all(c in "0123456789abcdefABCDEF" for c in key_text):
        seed = bytes.fromhex(key_text)
    else:
        try:
            padded = key_text + "=" * ((4 - len(key_text) % 4) % 4)
            if "-" in key_text or "_" in key_text:
                seed = base64.urlsafe_b64decode(padded.encode("ascii"))
            else:
                seed = base64.b64decode(padded.encode("ascii"), validate=True)
        except Exception as exc:
            raise RuntimeError(
                "TROGDOR_RELEASE_SIGNING_KEY must be a 32-byte Base64 or hex Ed25519 seed."
            ) from exc
    if len(seed) != 32:
        raise RuntimeError("TROGDOR_RELEASE_SIGNING_KEY Ed25519 seed must be exactly 32 bytes.")
    return kid, seed


def _find_openssl3() -> str:
    override = os.environ.get("TROGDOR_OPENSSL_BIN", "").strip()
    candidates: list[str] = []
    if override:
        candidates.append(override)
    candidates.extend(
        [
            "/opt/homebrew/opt/openssl@3/bin/openssl",
            "/usr/local/opt/openssl@3/bin/openssl",
            "/usr/bin/openssl",
            "/opt/homebrew/bin/openssl",
            "/usr/local/bin/openssl",
        ]
    )
    which_openssl = shutil.which("openssl")
    if which_openssl and which_openssl not in candidates:
        candidates.append(which_openssl)
    for candidate in candidates:
        path = pathlib.Path(candidate)
        if not path.is_file():
            continue
        try:
            proc = subprocess.run(
                [str(path), "version"],
                capture_output=True,
                text=True,
                check=False,
                timeout=5,
            )
        except OSError:
            continue
        if proc.returncode != 0:
            continue
        match = re.match(r"^OpenSSL\s+([0-9]+)\.", proc.stdout.strip())
        if match and int(match.group(1)) >= 3:
            return str(path)
    raise RuntimeError("OpenSSL 3.0+ (or Python cryptography) is required for Ed25519 manifest signing.")


def _write_private_temp_file(path: pathlib.Path, data: bytes) -> None:
    flags = os.O_CREAT | os.O_EXCL | os.O_WRONLY | getattr(os, "O_NOFOLLOW", 0)
    fd = os.open(str(path), flags, 0o600)
    with os.fdopen(fd, "wb") as handle:
        handle.write(data)


def _shred_and_unlink(path: pathlib.Path) -> None:
    try:
        if path.is_file() and not is_link(path):
            size = max(path.stat().st_size, 128)
            with path.open("r+b") as handle:
                handle.write(b"\x00" * size)
                handle.flush()
            path.unlink()
    except OSError:
        pass


def ed25519_public_key_from_seed(seed: bytes) -> bytes:
    if len(seed) != 32:
        raise RuntimeError("Ed25519 seed must be 32 bytes.")
    try:
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
        from cryptography.hazmat.primitives.serialization import Encoding, PublicFormat

        return Ed25519PrivateKey.from_private_bytes(seed).public_key().public_bytes(
            Encoding.Raw, PublicFormat.Raw
        )
    except ImportError:
        pass
    openssl = _find_openssl3()
    pkcs8_der = _PKCS8_ED25519_PREFIX + seed
    pem = (
        "-----BEGIN PRIVATE KEY-----\n"
        + base64.b64encode(pkcs8_der).decode("ascii")
        + "\n-----END PRIVATE KEY-----\n"
    ).encode("ascii")
    with tempfile.TemporaryDirectory(prefix="trogdor-ed25519-") as tmpdir:
        os.chmod(tmpdir, 0o700)
        key_path = pathlib.Path(tmpdir) / "key.pem"
        try:
            _write_private_temp_file(key_path, pem)
            proc = subprocess.run(
                [openssl, "pkey", "-in", str(key_path), "-pubout", "-outform", "DER"],
                capture_output=True,
                check=False,
                timeout=10,
            )
            if proc.returncode != 0:
                raise RuntimeError("OpenSSL failed to derive Ed25519 public key.")
            spki = proc.stdout
            if len(spki) != 44 or not spki.startswith(_SPKI_ED25519_PREFIX):
                raise RuntimeError("Unexpected Ed25519 SPKI output from OpenSSL.")
            return spki[len(_SPKI_ED25519_PREFIX) :]
        finally:
            _shred_and_unlink(key_path)


def ed25519_sign(seed: bytes, message: bytes) -> bytes:
    if len(seed) != 32:
        raise RuntimeError("Ed25519 seed must be 32 bytes.")
    try:
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

        sig = Ed25519PrivateKey.from_private_bytes(seed).sign(message)
        if len(sig) != 64:
            raise RuntimeError("Unexpected Ed25519 signature length.")
        return sig
    except ImportError:
        pass
    openssl = _find_openssl3()
    pkcs8_der = _PKCS8_ED25519_PREFIX + seed
    pem = (
        "-----BEGIN PRIVATE KEY-----\n"
        + base64.b64encode(pkcs8_der).decode("ascii")
        + "\n-----END PRIVATE KEY-----\n"
    ).encode("ascii")
    with tempfile.TemporaryDirectory(prefix="trogdor-ed25519-") as tmpdir:
        os.chmod(tmpdir, 0o700)
        key_path = pathlib.Path(tmpdir) / "key.pem"
        msg_path = pathlib.Path(tmpdir) / "msg.bin"
        try:
            _write_private_temp_file(key_path, pem)
            _write_private_temp_file(msg_path, message)
            proc = subprocess.run(
                [
                    openssl,
                    "pkeyutl",
                    "-sign",
                    "-rawin",
                    "-inkey",
                    str(key_path),
                    "-in",
                    str(msg_path),
                ],
                capture_output=True,
                check=False,
                timeout=10,
            )
            if proc.returncode != 0 or len(proc.stdout) != 64:
                raise RuntimeError("OpenSSL failed to produce a 64-byte Ed25519 signature.")
            return proc.stdout
        finally:
            _shred_and_unlink(key_path)
            _shred_and_unlink(msg_path)


def ed25519_verify(public_key: bytes, message: bytes, signature: bytes) -> bool:
    if len(public_key) != 32 or len(signature) != 64:
        return False
    try:
        from cryptography.exceptions import InvalidSignature
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey

        try:
            Ed25519PublicKey.from_public_bytes(public_key).verify(signature, message)
            return True
        except InvalidSignature:
            return False
    except ImportError:
        pass
    openssl = _find_openssl3()
    spki_der = _SPKI_ED25519_PREFIX + public_key
    pub_pem = (
        "-----BEGIN PUBLIC KEY-----\n"
        + base64.b64encode(spki_der).decode("ascii")
        + "\n-----END PUBLIC KEY-----\n"
    ).encode("ascii")
    with tempfile.TemporaryDirectory(prefix="trogdor-ed25519-") as tmpdir:
        os.chmod(tmpdir, 0o700)
        pub_path = pathlib.Path(tmpdir) / "pub.pem"
        msg_path = pathlib.Path(tmpdir) / "msg.bin"
        sig_path = pathlib.Path(tmpdir) / "sig.bin"
        _write_private_temp_file(pub_path, pub_pem)
        _write_private_temp_file(msg_path, message)
        _write_private_temp_file(sig_path, signature)
        proc = subprocess.run(
            [
                openssl,
                "pkeyutl",
                "-verify",
                "-pubin",
                "-inkey",
                str(pub_path),
                "-rawin",
                "-in",
                str(msg_path),
                "-sigfile",
                str(sig_path),
            ],
            capture_output=True,
            check=False,
            timeout=10,
        )
        return proc.returncode == 0


def generate_ephemeral_signing_key(
    kid: str = "dry-run-ephemeral",
) -> tuple[str, bytes]:
    if not safe_key_id(kid):
        raise RuntimeError("Invalid ephemeral signing key ID.")
    seed = secrets.token_bytes(32)
    pubkey = ed25519_public_key_from_seed(seed)
    spec = f"{kid}:{base64.b64encode(seed).decode('ascii')}"
    return spec, pubkey


def verify_publish_checksums_signature(
    sums_bytes: bytes,
    envelope_bytes: bytes,
    trusted_keys: dict[str, bytes],
) -> None:
    if not sums_bytes or len(sums_bytes) > UPDATER_MAX_SUMS_BYTES:
        raise RuntimeError("Invalid SHA256SUMS size.")
    if not envelope_bytes or len(envelope_bytes) > UPDATER_MAX_SUMS_SIG_BYTES:
        raise RuntimeError("Invalid SHA256SUMS.sig size.")
    if not trusted_keys:
        raise RuntimeError("No trusted verifying keys provided.")
    try:
        text = envelope_bytes.decode("utf-8")
        if "\x00" in text:
            raise ValueError("NUL byte")
        doc = json.loads(text)
    except Exception as exc:
        raise RuntimeError("Checksum signature envelope is invalid JSON.") from exc
    if not isinstance(doc, dict) or set(doc.keys()) != {"v", "alg", "kid", "sig"}:
        raise RuntimeError("Checksum signature envelope has unexpected fields.")
    if doc["v"] != 1 or type(doc["v"]) is not int:
        raise RuntimeError("Unsupported checksum signature envelope version.")
    if doc["alg"] != "Ed25519":
        raise RuntimeError("Unsupported checksum signature algorithm.")
    kid = doc["kid"]
    if not isinstance(kid, str) or not safe_key_id(kid) or kid not in trusted_keys:
        raise RuntimeError("Checksum signature key ID is not trusted.")
    sig_text = doc["sig"]
    if not isinstance(sig_text, str):
        raise RuntimeError("Checksum signature field must be Base64 text.")
    try:
        sig = base64.b64decode(sig_text.strip().encode("ascii"), validate=True)
    except Exception as exc:
        raise RuntimeError("Checksum signature is not valid Base64.") from exc
    if len(sig) != 64 or not ed25519_verify(trusted_keys[kid], sums_bytes, sig):
        raise RuntimeError("Checksum signature verification failed.")


def sign_publish_checksums(
    sums_path: pathlib.Path,
    signing_key_spec: str,
    dest_sig: pathlib.Path | None = None,
) -> pathlib.Path:
    """Deterministically sign ``SHA256SUMS`` into versioned JSON ``SHA256SUMS.sig``."""
    if sums_path.name != SUMS_NAME:
        raise RuntimeError("Checksum manifest must be named SHA256SUMS.")
    reject_symlink_chain(sums_path)
    if is_link(sums_path) or not sums_path.is_file():
        raise RuntimeError(f"Checksum manifest must be a regular file: {sums_path}")
    sums_bytes = sums_path.read_bytes()
    if not sums_bytes or len(sums_bytes) > UPDATER_MAX_SUMS_BYTES:
        raise RuntimeError("Checksum manifest size is out of bounds.")
    target = sums_path.parent / SUMS_SIG_NAME if dest_sig is None else dest_sig
    if target.name != SUMS_SIG_NAME:
        raise RuntimeError("Checksum signature path must be named SHA256SUMS.sig.")
    require_asset_name(target.name, "Checksum signature")
    kid, seed = parse_release_signing_key(signing_key_spec)
    pubkey = ed25519_public_key_from_seed(seed)
    signature = ed25519_sign(seed, sums_bytes)
    envelope = (
        json.dumps(
            {
                "v": 1,
                "alg": "Ed25519",
                "kid": kid,
                "sig": base64.b64encode(signature).decode("ascii"),
            },
            separators=(",", ":"),
        )
        + "\n"
    ).encode("utf-8")
    verify_publish_checksums_signature(sums_bytes, envelope, {kid: pubkey})
    fd, tmp = _open_atomic_staging_file(target)
    try:
        with os.fdopen(fd, "wb") as handle:
            handle.write(envelope)
        os.chmod(tmp, 0o644)
        os.replace(tmp, target)
    except Exception:
        _discard_staged(tmp)
        raise
    return target


def validate_release_secrets(env: dict[str, str]) -> None:
    required = (
        "APPLE_DEVELOPER_ID",
        "APPLE_CERTIFICATE_P12",
        "APPLE_CERTIFICATE_PASSWORD",
        "TROGDOR_RELEASE_SIGNING_KEY",
    )
    missing = [key for key in required if not env.get(key, "").strip()]
    methods = (("APPLE_NOTARY_KEY", "APPLE_NOTARY_KEY_ID", "APPLE_NOTARY_ISSUER"),
               ("APPLE_NOTARY_APPLE_ID", "APPLE_NOTARY_PASSWORD", "APPLE_NOTARY_TEAM_ID"))
    for method in methods:
        if any(env.get(k) for k in method) and not all(env.get(k) for k in method):
            missing.extend(k for k in method if not env.get(k))
    if not any(all(env.get(k) for k in method) for method in methods):
        missing.append("one complete APPLE_NOTARY_* credential set")
    if missing:
        raise RuntimeError("Public RC/stable releases require signing secrets: " + ", ".join(missing) + ". Use dry_run=true to test packaging.")
    parse_release_signing_key(env["TROGDOR_RELEASE_SIGNING_KEY"])


def platform_archive_names(version: str, os_name: str, suffixes: tuple[str, ...]) -> tuple[str, ...]:
    names = tuple(
        f"trogdor-{version}-{os_name}-{arch}{suffix}"
        for arch in ("arm64", "x86_64")
        for suffix in suffixes
    )
    if any(not asset_name_ok(name) for name in names):
        raise RuntimeError(
            f"Cargo version {version!r} cannot form an updater asset name. "
            "src/updater.rs allows only ASCII letters, digits, '.', '_' and '-'."
        )
    return names


def workflow_publish_names(version: str) -> tuple[str, ...]:
    """Artifacts ``.github/workflows/release.yml`` may upload, in SHA256SUMS order.

    The ``.tar.gz`` names are ``platform_asset_name`` in ``src/updater.rs``.
    The Windows ``.zip`` is the download archive from ``bundle-windows.py``.
    macOS disk images use the ``Trogdor-<version>-macos-<arch>.dmg`` stem.
    The two ``macos-x86_64`` names are optional. ``write_publish_checksums``
    includes them only when both are present.
    """
    names = (
        f"trogdor-{version}-macos-arm64.tar.gz",
        f"Trogdor-{version}-macos-arm64.dmg",
        f"trogdor-{version}-macos-x86_64.tar.gz",
        f"Trogdor-{version}-macos-x86_64.dmg",
        f"trogdor-{version}-linux-x86_64.tar.gz",
        f"trogdor-{version}-windows-x86_64.zip",
        f"trogdor-{version}-windows-x86_64.tar.gz",
    )
    for name in names:
        require_asset_name(name, "Release artifact")
    return names


def _intel_macos_names(version: str) -> tuple[str, str]:
    return (
        f"trogdor-{version}-macos-x86_64.tar.gz",
        f"Trogdor-{version}-macos-x86_64.dmg",
    )


def write_publish_checksums(dist: pathlib.Path, repo_root: pathlib.Path) -> pathlib.Path:
    """Write unified ``SHA256SUMS`` for the release workflow and re-read it.

    ``dist`` must contain every required publish artifact. The Intel macOS
    ``.tar.gz`` and ``.dmg`` are included together when both exist. A previous
    ``SHA256SUMS`` in ``dist`` is replaced.
    """
    if is_link(dist) or not dist.is_dir():
        raise RuntimeError(f"Artifact directory must be a real directory: {dist}")
    version = cargo_version(repo_root)
    expected = workflow_publish_names(version)
    intel = _intel_macos_names(version)
    required = tuple(name for name in expected if name not in intel)
    found: list[str] = []
    stale_sig = dist / SUMS_SIG_NAME
    if is_link(stale_sig):
        raise RuntimeError(f"Refusing to follow symbolic link at {stale_sig}")
    if stale_sig.exists():
        if not stale_sig.is_file():
            raise RuntimeError(f"Refusing to remove non-file signature path: {stale_sig}")
        stale_sig.unlink()
    for path in dist.iterdir():
        if path.name in (SUMS_NAME, SUMS_SIG_NAME):
            continue
        if is_link(path) or not path.is_file():
            raise RuntimeError(f"Release artifact must be a regular file: {path}")
        found.append(path.name)
    present_intel = [name for name in intel if name in found]
    if present_intel and len(present_intel) != len(intel):
        raise RuntimeError(
            "Intel macOS artifacts must be uploaded together. "
            f"Found: {', '.join(present_intel)}. Expected both: {', '.join(intel)}."
        )
    selected = tuple(name for name in expected if name not in intel or name in present_intel)
    missing = [name for name in required if name not in found]
    extra = sorted(name for name in found if name not in expected)
    if missing or extra:
        raise RuntimeError(
            "Release artifact set does not match workflow_publish_names. "
            f"Missing: {', '.join(missing) or '(none)'}. "
            f"Unexpected: {', '.join(extra) or '(none)'}."
        )
    dest = dist / SUMS_NAME
    write_checksums([dist / name for name in selected], dest)
    text = dest.read_text(encoding="ascii")
    lines = text.splitlines()
    if len(lines) != len(selected) or text.count("\n") != len(selected):
        raise RuntimeError("SHA256SUMS line count does not match the publish set.")
    for line, name in zip(lines, selected):
        if len(line) < 67 or line[64:66] != "  " or line[66:] != name:
            raise RuntimeError(
                "Checksum line is not 64 hex digits, two spaces, and the asset basename."
            )
        hexpart = line[:64]
        if any(char not in "0123456789abcdef" for char in hexpart):
            raise RuntimeError("Checksum digest is not lowercase hex.")
        if sha256_file(dist / name) != hexpart:
            raise RuntimeError(f"Checksum did not match for {name}.")
    return dest


def require_archive_basename(name: str, allowed: tuple[str, ...]) -> None:
    if name not in allowed:
        raise RuntimeError(
            "Archive filename must match the release asset name "
            "(src/updater.rs platform_asset_name, plus the Windows .zip download name). "
            f"Expected one of: {', '.join(allowed)}. Got {name}."
        )


def is_trusted_ostree_home_symlink(
    candidate: pathlib.Path = pathlib.Path("/home"),
    expected_uid: int = 0,
) -> bool:
    """Return True only for root-owned OS-managed ``/home -> /var/home`` on ostree Linux."""
    if not candidate.is_symlink():
        return False
    try:
        st = os.lstat(candidate)
        if st.st_uid != expected_uid:
            return False
        raw_target = os.readlink(candidate).rstrip("/")
    except OSError:
        return False
    if raw_target not in ("/var/home", "var/home"):
        return False
    resolved = (
        pathlib.Path(raw_target)
        if raw_target.startswith("/")
        else candidate.parent / raw_target
    )
    return resolved.is_dir() and not is_link(resolved)


def reject_symlink_chain(path: pathlib.Path, stop_at: pathlib.Path | None = None) -> None:
    """Refuse if ``path`` or any existing parent (up to ``stop_at``) is a symlink.

    macOS ``/tmp``, ``/var``, and ``/etc`` are skipped: they are symlinks into
    ``/private`` and ``tempfile`` lives under them. On ostree Linux distros
    (Silverblue, Kinoite, Bazzite), root-owned ``/home -> /var/home`` is skipped.
    """
    cur = path
    checked: list[pathlib.Path] = []
    while True:
        checked.append(cur)
        if stop_at is not None and cur == stop_at:
            break
        if cur.parent == cur:
            break
        cur = cur.parent

    for candidate in reversed(checked):
        if str(candidate) in ("/tmp", "/var", "/etc"):
            continue
        if os.name == "posix" and str(candidate) == "/home" and is_trusted_ostree_home_symlink(candidate, 0):
            continue
        if is_link(candidate):
            raise RuntimeError(f"Refusing to follow symbolic link at {candidate}")


def reject_path_inside(child: pathlib.Path, parent: pathlib.Path, purpose: str, container: str) -> None:
    try:
        child.resolve().relative_to(parent.resolve())
    except ValueError:
        return
    raise RuntimeError(f"Refusing to write the {purpose} inside the {container}: {child}")


def tar_component_ok(text: str) -> bool:
    if not text or len(text) > 255 or text in (".", ".."):
        return False
    return all(32 <= ord(char) <= 126 and char not in "\\:" for char in text)


def check_arcname(arcname: str) -> None:
    parts = arcname.split("/")
    if (
        not arcname
        or arcname.startswith("/")
        or "\\" in arcname
        or not parts
        or len(parts) > UPDATER_MAX_PATH_COMPONENTS
        or any(not tar_component_ok(part) for part in parts)
    ):
        raise RuntimeError(f"Release archive path is not allowed: {arcname}")


def _reserve(count: int, uncompressed: int, size: int) -> tuple[int, int]:
    count += 1
    if count > UPDATER_MAX_TAR_ENTRIES:
        raise RuntimeError("Release archive has too many entries.")
    uncompressed += size
    if uncompressed > UPDATER_MAX_UNCOMPRESSED_BYTES:
        raise RuntimeError("Release archive is too large to unpack.")
    return count, uncompressed


def assert_real_dir(path: pathlib.Path) -> None:
    if is_link(path):
        raise RuntimeError(f"Refusing to follow symbolic link at {path}")
    if not path.is_dir():
        raise RuntimeError(f"Expected real directory at {path}")


def assert_real_file(path: pathlib.Path) -> int:
    if is_link(path):
        raise RuntimeError(f"Refusing to follow symbolic link at {path}")
    if not path.is_file():
        raise RuntimeError(f"Refusing to archive special file {path}")
    size = path.stat().st_size
    if size > UPDATER_MAX_ENTRY_BYTES:
        raise RuntimeError(f"Release archive entry is too large: {path}")
    return size


class TarArchiveWriter:
    def __init__(self, tar: tarfile.TarFile) -> None:
        self._tar = tar
        self._count = 0
        self._uncompressed = 0
        self._seen: set[str] = set()

    def add_dir(self, arcname: str, path: pathlib.Path) -> None:
        self._claim(arcname, 0)
        assert_real_dir(path)
        info = tarfile.TarInfo(arcname)
        info.type = tarfile.DIRTYPE
        info.mode = 0o755
        info.size = 0
        self._stamp(info)
        self._tar.addfile(info)

    def add_file(self, arcname: str, path: pathlib.Path, *, mode: int | None = None) -> None:
        size = assert_real_file(path)
        self._claim(arcname, size)
        info = tarfile.TarInfo(arcname)
        info.type = tarfile.REGTYPE
        if mode is None:
            info.mode = 0o755 if (path.stat().st_mode & 0o111) else 0o644
        else:
            info.mode = mode
        info.size = size
        self._stamp(info)
        with path.open("rb") as handle:
            self._tar.addfile(info, handle)

    def _claim(self, arcname: str, size: int) -> None:
        check_arcname(arcname)
        if arcname in self._seen:
            raise RuntimeError(f"Release archive contains a duplicate path: {arcname}")
        self._seen.add(arcname)
        self._count, self._uncompressed = _reserve(self._count, self._uncompressed, size)

    @staticmethod
    def _stamp(info: tarfile.TarInfo) -> None:
        info.uid = 0
        info.gid = 0
        info.uname = ""
        info.gname = ""
        info.mtime = 0


class ZipArchiveWriter:
    def __init__(self, archive: zipfile.ZipFile) -> None:
        self._archive = archive
        self._count = 0
        self._uncompressed = 0
        self._seen: set[str] = set()

    def add_file(self, arcname: str, path: pathlib.Path) -> None:
        size = assert_real_file(path)
        check_arcname(arcname)
        if arcname in self._seen:
            raise RuntimeError(f"Release archive contains a duplicate path: {arcname}")
        self._seen.add(arcname)
        self._count, self._uncompressed = _reserve(self._count, self._uncompressed, size)
        mode = 0o755 if (path.stat().st_mode & 0o111) else 0o644
        info = zipfile.ZipInfo(filename=arcname, date_time=(1980, 1, 1, 0, 0, 0))
        info.compress_type = zipfile.ZIP_DEFLATED
        info.create_system = 3
        info.external_attr = (mode & 0o777) << 16
        with path.open("rb") as src, self._archive.open(info, "w") as dst:
            shutil.copyfileobj(src, dst, length=1024 * 1024)


def _open_atomic_staging_file(dest: pathlib.Path) -> tuple[int, pathlib.Path]:
    reject_symlink_chain(dest)
    if is_link(dest) or (dest.exists() and not dest.is_file()):
        raise RuntimeError(f"Refusing to overwrite non-file at {dest}")
    dest.parent.mkdir(parents=True, exist_ok=True)
    if is_link(dest.parent) or not dest.parent.is_dir():
        raise RuntimeError(f"Expected real directory at {dest.parent}")
    flags = os.O_CREAT | os.O_EXCL | os.O_WRONLY | getattr(os, "O_NOFOLLOW", 0)
    for _ in range(8):
        tmp = dest.parent / f".{dest.name}.partial.{secrets.token_hex(16)}"
        try:
            fd = os.open(str(tmp), flags, 0o600)
            return fd, tmp
        except FileExistsError:
            continue
    raise RuntimeError(f"Could not allocate atomic staging path in {dest.parent}")


def _finish_staged(tmp: pathlib.Path, dest: pathlib.Path) -> None:
    if is_link(tmp) or not tmp.is_file():
        raise RuntimeError(f"Unexpected staging entry at {tmp}")
    if tmp.stat().st_size > UPDATER_MAX_ARCHIVE_BYTES:
        raise RuntimeError(
            "Release archive is "
            f"{tmp.stat().st_size} bytes; the updater accepts at most "
            f"{UPDATER_MAX_ARCHIVE_BYTES}."
        )
    os.chmod(tmp, 0o644)
    os.replace(tmp, dest)


def _discard_staged(tmp: pathlib.Path) -> None:
    try:
        if tmp.exists() and not is_link(tmp):
            tmp.unlink()
    except OSError:
        pass


@contextmanager
def ustar_gzip(dest: pathlib.Path) -> Iterator[TarArchiveWriter]:
    fd, tmp = _open_atomic_staging_file(dest)
    try:
        with os.fdopen(fd, "wb") as raw_handle:
            with tarfile.open(fileobj=raw_handle, mode="w:gz", format=tarfile.USTAR_FORMAT) as tar:
                writer = TarArchiveWriter(tar)
                yield writer
                if not writer._seen:
                    raise RuntimeError("Release archive is empty.")
        _finish_staged(tmp, dest)
    except Exception:
        _discard_staged(tmp)
        raise


@contextmanager
def zip_archive(dest: pathlib.Path) -> Iterator[ZipArchiveWriter]:
    fd, tmp = _open_atomic_staging_file(dest)
    try:
        with os.fdopen(fd, "wb") as raw_handle:
            with zipfile.ZipFile(raw_handle, "w") as archive:
                writer = ZipArchiveWriter(archive)
                yield writer
                if not writer._seen:
                    raise RuntimeError("Release archive is empty.")
        _finish_staged(tmp, dest)
    except Exception:
        _discard_staged(tmp)
        raise


def sha256_file(path: pathlib.Path) -> str:
    if is_link(path) or not path.is_file():
        raise RuntimeError(f"Refusing to hash non-regular file {path}")
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def write_checksums(artifacts: list[pathlib.Path], dest: pathlib.Path) -> None:
    """Write GNU-style lines: 64 hex digits, two spaces, asset basename."""
    if not artifacts:
        raise RuntimeError("--checksums requires --archive.")
    if dest.name != SUMS_NAME:
        raise RuntimeError(
            "Checksum path must be named SHA256SUMS (src/updater.rs SUMS_NAME)."
        )
    require_asset_name(dest.name, "Checksum")
    reject_symlink_chain(dest)
    if is_link(dest) or (dest.exists() and not dest.is_file()):
        raise RuntimeError(f"Refusing to overwrite non-file at {dest}")
    lines: list[str] = []
    seen: set[str] = set()
    for artifact in artifacts:
        if is_link(artifact) or not artifact.is_file():
            raise RuntimeError(f"Refusing to checksum non-regular file {artifact}")
        if dest.exists() and dest.resolve() == artifact.resolve():
            raise RuntimeError("Refusing to overwrite a release artifact with SHA256SUMS.")
        require_asset_name(artifact.name, "Checksum entry")
        if artifact.name in seen:
            raise RuntimeError(f"Checksum file would repeat {artifact.name}.")
        seen.add(artifact.name)
        lines.append(f"{sha256_file(artifact)}  {artifact.name}\n")
    payload = "".join(lines).encode("ascii")
    if len(payload) > UPDATER_MAX_SUMS_BYTES:
        raise RuntimeError("Checksum file is too large.")
    fd, tmp = _open_atomic_staging_file(dest)
    try:
        with os.fdopen(fd, "wb") as handle:
            handle.write(payload)
        os.chmod(tmp, 0o644)
        os.replace(tmp, dest)
    except Exception:
        _discard_staged(tmp)
        raise
