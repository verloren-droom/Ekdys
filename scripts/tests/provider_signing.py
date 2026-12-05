"""In-memory Ed25519 fixture signing using the installed OpenSSL EVP API.

The fixed RFC 8032 test key is public test data, never a deployment identity.
Only tests import this adapter; product code neither loads it nor signs frames.
"""
import ctypes
from functools import cache
from pathlib import Path
import subprocess
import sys


_PUBLIC_KEY = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
_TEST_SEED = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60"


def public_key():
    return _PUBLIC_KEY


@cache
def _library():
    result = subprocess.run(["pkg-config", "--variable=libdir", "libcrypto"],
                            capture_output=True, text=True, check=True, timeout=5)
    directory = result.stdout.strip()
    if not directory or len(directory) > 4096 or not Path(directory).is_absolute():
        raise RuntimeError("provider_fixture_crypto_path")
    name = "libcrypto.dylib" if sys.platform == "darwin" else "libcrypto.so"
    library = ctypes.CDLL(str(Path(directory) / name))
    pointer, size = ctypes.c_void_p, ctypes.c_size_t
    signatures = {
        "EVP_PKEY_new_raw_private_key_ex": ([pointer, ctypes.c_char_p, ctypes.c_char_p, pointer, size], pointer),
        "EVP_PKEY_get_raw_public_key": ([pointer, pointer, ctypes.POINTER(size)], ctypes.c_int),
        "EVP_PKEY_free": ([pointer], None),
        "EVP_MD_CTX_new": ([], pointer),
        "EVP_MD_CTX_free": ([pointer], None),
        "EVP_DigestSignInit": ([pointer, pointer, pointer, pointer, pointer], ctypes.c_int),
        "EVP_DigestSign": ([pointer, pointer, ctypes.POINTER(size), pointer, size], ctypes.c_int),
    }
    for symbol, (arguments, returned) in signatures.items():
        function = getattr(library, symbol)
        function.argtypes = arguments
        function.restype = returned
    return library


def sign(message):
    if not isinstance(message, bytearray) or len(message) > 256:
        raise ValueError("provider_fixture_message")
    library = _library()
    seed = bytearray.fromhex(_TEST_SEED)
    seed_view = (ctypes.c_ubyte * len(seed)).from_buffer(seed)
    key = context = None
    try:
        key = library.EVP_PKEY_new_raw_private_key_ex(None, b"ED25519", None,
                                                    seed_view, len(seed))
        if not key:
            raise RuntimeError("provider_fixture_key")
        public = (ctypes.c_ubyte * 32)()
        public_size = ctypes.c_size_t(32)
        if (library.EVP_PKEY_get_raw_public_key(key, public, ctypes.byref(public_size)) != 1
                or public_size.value != 32 or bytes(public).hex() != _PUBLIC_KEY):
            raise RuntimeError("provider_fixture_public_key")
        context = library.EVP_MD_CTX_new()
        if not context or library.EVP_DigestSignInit(context, None, None, None, key) != 1:
            raise RuntimeError("provider_fixture_sign_init")
        output = (ctypes.c_ubyte * 64)()
        output_size = ctypes.c_size_t(64)
        # from_buffer borrows the caller's single mutable secret-message owner.
        data = (ctypes.c_ubyte * len(message)).from_buffer(message)
        if (library.EVP_DigestSign(context, output, ctypes.byref(output_size), data, len(message)) != 1
                or output_size.value != 64):
            raise RuntimeError("provider_fixture_sign")
        return bytes(output)
    finally:
        if context:
            library.EVP_MD_CTX_free(context)
        if key:
            library.EVP_PKEY_free(key)
        seed[:] = bytes(len(seed))
