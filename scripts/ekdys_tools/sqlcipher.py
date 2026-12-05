"""Shared native SQLCipher input selection and receipt validation."""
import hashlib
import os

from scripts import ROOT
from scripts.ekdys_tools.rust_toolchain import rust_environment
from scripts.ekdys_tools.validation import require


def digest(path, limit=64 * 1024 * 1024):
    require(path.is_file() and not path.is_symlink(), "storage_check_file_type")
    require(path.stat().st_size <= limit, "storage_check_file_limit")
    return hashlib.sha256(path.read_bytes()).hexdigest()


def storage_environment(prefix):
    """Select an explicit native build without selecting a product or test target."""
    prefix = prefix.resolve(strict=True)
    native = prefix / "lib/libsqlcipher.a"
    header = prefix / "include/sqlcipher/sqlite3.h"
    native_hash, header_hash = digest(native), digest(header)
    environment = os.environ.copy()
    environment.setdefault("CARGO_HOME", str(ROOT / ".cache/cargo"))
    environment = rust_environment(environment)
    environment.update(SQLCIPHER_LIB_DIR=str(prefix / "lib"),
                       SQLCIPHER_INCLUDE_DIR=str(header.parent), SQLCIPHER_STATIC="1",
                       PKG_CONFIG_PATH=str(prefix / "lib/pkgconfig"),
                       PKG_CONFIG_LIBDIR=str(prefix / "lib/pkgconfig"))
    return environment, {"native_library": native_hash, "native_header": header_hash}
