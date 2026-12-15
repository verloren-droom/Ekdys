"""Build the ARM64 CLI and worker for Android's package-managed native directory."""
import hashlib
from pathlib import Path
import platform
import shlex
import shutil
import tomllib
from zipfile import ZipFile

from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.client_artifacts import check_host_assets
from scripts.ekdys_tools.client_metadata import runtime_digests, write_client_metadata


TARGET = 'aarch64-linux-android'
ABI = 'arm64-v8a'
PROGRAMS = {'ekdys-cli': 'libekdys_cli.so', 'ekdys-worker': 'libekdys_worker.so'}
ACCOUNT_ADAPTER = 'libekdys_account.so'
PAGE_ALIGNMENT = '-Wl,-z,max-page-size=16384'


def android_toolchain(ndk):
    host = {'Darwin': 'darwin-x86_64', 'Linux': 'linux-x86_64'}.get(platform.system())
    if host is None:
        raise RuntimeError('Android runtime building requires the macOS or Linux NDK')
    return ndk.resolve() / 'toolchains/llvm/prebuilt' / host / 'bin'


def build_runtime(root, app, ndk, env, run, *, offline=False):
    tools = android_toolchain(ndk)
    linker = tools / 'aarch64-linux-android24-clang'
    ar = tools / 'llvm-ar'
    if not linker.is_file() or not ar.is_file():
        raise RuntimeError('The selected Android NDK is missing its ARM64 toolchain')
    rust = dict(env,
                CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=str(linker),
                CC_aarch64_linux_android=str(linker), AR_aarch64_linux_android=str(ar),
                BINDGEN_EXTRA_CLANG_ARGS=shlex.join([
                    '--target=aarch64-linux-android24',
                    f'--sysroot={tools.parent / "sysroot"}',
                ]))
    native_flags = rust.get('CARGO_ENCODED_RUSTFLAGS')
    flags = (native_flags.split('\x1f') if native_flags else
             shlex.split(rust.get('RUSTFLAGS') or rust.get('CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS', '')))
    rust['CARGO_ENCODED_RUSTFLAGS'] = '\x1f'.join([*flags, '-C', f'link-arg={PAGE_ALIGNMENT}'])
    target = root / 'target'
    run('android-runtime', [env['CARGO'], 'build', '--locked', '--release',
        *(['--offline'] if offline else []), '--target-dir', target, '--target', TARGET,
        '-p', 'ekdys-cli', '-p', 'ekdys-worker'], selected=rust, timeout=600)
    output = target / TARGET / 'release'
    digests = runtime_digests(output)
    installed = app / 'android/app/ekdys-runtime' / ABI
    installed.mkdir(parents=True, exist_ok=True)
    for program, name in PROGRAMS.items():
        binary = installed / name
        candidate = binary.with_suffix('.new')
        shutil.copyfile(output / program, candidate)
        candidate.replace(binary)
    version = tomllib.loads((root / 'Cargo.toml').read_text())['workspace']['package']['version']
    write_client_metadata(app, {'version': version, 'target': TARGET, 'flavor': 'reference'},
                          runtime=digests)
    adapter = installed / ACCOUNT_ADAPTER
    run('android-account-transport', [linker, '-std=c17', '-Wall', '-Wextra', '-Werror',
        '-O2', '-shared', '-fPIC', '-fvisibility=hidden', '-fstack-protector-strong',
        '-Wl,-z,noexecstack', '-Wl,-z,relro,-z,now', '-Wl,--gc-sections,--strip-all', PAGE_ALIGNMENT,
        app / 'android/app/src/main/c/account_transport.c', '-o', adapter], selected=rust)
    digests['account-transport'] = file_sha256(adapter)
    return digests


def verify_runtime(apk: Path, digests):
    with ZipFile(apk) as archive:
        check_host_assets(archive.namelist())
        for program, name in {**PROGRAMS, 'account-transport': ACCOUNT_ADAPTER}.items():
            member = f'lib/{ABI}/{name}'
            if archive.namelist().count(member) != 1:
                raise RuntimeError(f'Android APK must contain exactly one {member}')
            with archive.open(member) as source:
                if hashlib.file_digest(source, 'sha256').hexdigest() != digests[program]:
                    raise RuntimeError(f'Android packaging changed {program}')
