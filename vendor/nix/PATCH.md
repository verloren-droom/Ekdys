# Local Unix boundary patches

This is the complete published `nix` 0.31.3 crate already present in the local
crates.io registry. Its original registry checksum is
`cf20d2fde8ff38632c426f1165ed7436270b44f199fc55284c38276f9db47c3d`.
Upstream is <https://github.com/nix-rust/nix>; the original MIT license,
manifests, sources, tests and `.cargo_vcs_info.json` are retained unchanged
except for the source and standalone lock changes below. Registry-local `.cargo-ok` and
`.cargo-checksum.json` markers are not part of this copy.

The macOS process feature in `src/unistd.rs` wraps the existing libc
`proc_pidinfo(PROC_PIDLISTFDS)` binding for the calling process. It checks
the byte count and returns the filled portion of a borrowed buffer. Callers
that need an exhaustive allowlist reserve an extra slot to detect overflow.

Other source changes cover `src/spawn.rs`, Linux `src/sys/pidfd.rs` with its
`src/sys/mod.rs` declaration, and the macOS RLIMIT_NPROC cfg in
`src/sys/resource.rs`, plus the `tcgetattr` buffer in `src/sys/termios.rs`. The resource change exposes the existing libc constant through
the existing safe resource wrappers, without another FFI block or dependency. The standalone Cargo.lock also
aligns libc 0.2.186 to the product workspace's already locked 0.2.191, whose
Darwin bindings contain addchdir_np. The product lock and resolved dependencies
are unchanged. POSIX spawn attribute and file-action setup
functions return zero on success and an error number directly on failure.
The original wrappers used `Errno::result`, which checks the `-1` syscall
sentinel and can accept a positive error number as success. A private safe
helper now checks zero explicitly and converts every nonzero result with
`Errno::from_raw`. All attribute and file-action init, set, get and reinit
wrappers use that result check. The already correct `posix_spawn` and
`posix_spawnp` calls remain unchanged.

After successful destruction, reinit forgets the destroyed wrapper and calls
the checked `Self::init()`. If initialization fails, no owner containing the
destroyed object reaches Drop. The crate version and dependency declarations remain unchanged.

The safe `add_chdir` method wraps
`posix_spawn_file_actions_addchdir_np` on macOS (available since 10.15) and Linux GNU/musl. The already locked libc 0.2.191 declares these target bindings; no new FFI block or dependency is added for Linux. It borrows
the path via the existing NixPath conversion and preserves positive errno
failures. Its single FFI unsafe block follows the adjacent file-action wrappers;
no unsafe enters the first-party workspace. The executor uses only `/`, before
exec, and refuses setup/spawn failure. It never changes the parent directory.

The original two regression tests in `src/spawn.rs` exercise real OS responses for invalid
dup2/close descriptors, reuse after action reinit, and attribute flags across
reinit. The integration's root collaborator ran the library tests filtered to
`spawn::tests` with the `process` feature, upstream `test_spawn` tests, and
the executor's spawn failure, descriptor inheritance, repeated wait and
cleanup regressions using the workspace patch. Actual invocations, results,
preserved failed attempts and verification limits are recorded in the project's
[M2 closeout](../../docs/development/m2/closeout.md#默认拒绝继承与响应半关闭)
and [progress](../../docs/development/progress.md). No failure injection for OS
allocation failure or broader platform qualification is claimed.

The directory wrapper additionally rejects NUL paths without changing the
parent. A real executor journey records cwd before the replacement worker
changes it, checks `/`, confirms the parent cwd after success and spawn failure,
and executes a fresh legal call. Current evidence and limits are in
[history](../../docs/development/history/host.md#m3-worker启动边界收紧).

The Linux-only `pidfd_open(Pid) -> Result<OwnedFd>` wrapper requires the
existing process feature and Linux 5.3 or later. It uses libc's existing
architecture-specific syscall number with scalar PID and zero flags. The
kernel atomically sets close-on-exec. The syscall's negative error sentinel is
checked before transferring its newly allocated descriptor into `OwnedFd`;
its two narrowly scoped unsafe expressions do not enter the first-party
workspace. No libc version or Cargo feature dependency is added.

The executor uses the descriptor solely for pollable exit notification while
retaining its existing direct-child waitpid and signal owner. This wrapper
neither reaps nor signals a process. Open or polling errors reject the call
and invoke the existing cleanup path; no successful response is inferred from
readiness. The Linux executor regressions cover live versus exited children,
normal and signal status, close-on-exec, already reaped state and invalid PID.
Actual execution and performance results are maintained in project progress;
the wrapper alone does not establish a latency bound or qualification on an
untested kernel. Recheck an equivalent upstream wrapper when updating nix.

The termios wrapper zero-initializes the entire libc output structure before
`tcgetattr`. On the selected Linux musl target the call populates the kernel's
19 active control characters while the libc structure has 32 entries. Reading
the complete previously uninitialized structure exposed indeterminate tail
bytes and caused false mode/restore failures. All active flags, baud rates,
line discipline and control characters are still compared. No new FFI or unsafe
block is introduced; the version and product lock remain unchanged. Actual
Linux controlling-PTY rejection and repaired operation evidence are retained
in the project's [history](../../docs/development/history/server.md#共享私密终端与配置前端).

On macOS, `unistd::set_process_name` sets the calling process's diagnostic name
using Darwin's `CTL_KERN / KERN_PROCNAME` MIB. The wrapper borrows a C string
for the duration of one call and returns the OS result.

The KEXT control protocol and utun interface-name socket option, along with
their tests, use the macOS scope of the corresponding libc constants. The
shared socket module can still be compiled on iOS.
