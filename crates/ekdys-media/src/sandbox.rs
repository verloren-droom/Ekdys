//! Fixed Linux media boundary, installed before backend entry or input.
use nix::{
    dir::Dir,
    fcntl::OFlag,
    libc,
    sys::{
        prctl,
        resource::{Resource, getrlimit, setrlimit},
        signal::Signal,
        socket::{SockType, UnixAddr, getpeername, getsockname, getsockopt, sockopt},
        stat::{Mode, SFlag, fstat},
        statfs::{PROC_SUPER_MAGIC, fstatfs},
    },
    unistd::{getegid, geteuid, getppid},
};
use seccompiler::{
    BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter,
    SeccompRule, TargetArch,
};
use std::{
    collections::BTreeMap,
    io,
    os::fd::{AsFd, AsRawFd},
};

const UNAVAILABLE: &str = "media_isolation_unavailable";
// Address space includes VM, Rust/C allocations, mappings and the stack.
// This is a hard virtual-address bound, not a claim about physical RSS.
const ADDRESS_SPACE_BYTES: u64 = 128 * 1024 * 1024;

fn check_stdio() -> Result<(), &'static str> {
    let input = fstat(io::stdin().as_fd()).map_err(|_| "media_channel_metadata")?;
    let output = fstat(io::stdout().as_fd()).map_err(|_| "media_channel_metadata")?;
    let diagnostic = fstat(io::stderr().as_fd()).map_err(|_| "media_channel_metadata")?;
    // An allowed FD number is insufficient: stdin and stdout must name the
    // same anonymous endpoint, not two sockets with the same peer identity.
    // Diagnostics must use the bounded parent-owned pipe.
    if input.st_mode & SFlag::S_IFMT.bits() != SFlag::S_IFSOCK.bits()
        || output.st_mode & SFlag::S_IFMT.bits() != SFlag::S_IFSOCK.bits()
        || (input.st_dev, input.st_ino) != (output.st_dev, output.st_ino)
        || diagnostic.st_mode & SFlag::S_IFMT.bits() != SFlag::S_IFIFO.bits()
    {
        return Err("media_channel_type");
    }
    Ok(())
}

fn check_descriptors() -> Result<(), &'static str> {
    check_stdio()?;
    // This trusted entry has opened no other application resources and has
    // not run plugin code or created threads. Reject inherited ownership;
    // lowering NOFILE or denying reads does not release a pipe or a lock.
    let directory = Dir::open(
        "/proc/self/fd",
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC | OFlag::O_NOFOLLOW,
        Mode::empty(),
    )
    .map_err(|_| "media_inherited_descriptors")?;
    if fstatfs(&directory)
        .map_err(|_| "media_inherited_descriptors")?
        .filesystem_type()
        != PROC_SUPER_MAGIC
    {
        return Err("media_inherited_descriptors");
    }
    let directory_fd = directory.as_raw_fd();
    if directory_fd != 4 {
        return Err("media_inherited_descriptors");
    }
    let mut seen = 0;
    // Six expected entries: '.', '..', stdio and this temporary directory.
    // Never scan a numeric FD range, follow targets, or collect a snapshot.
    for (index, entry) in directory.into_iter().enumerate() {
        if index >= 7 {
            return Err("media_inherited_descriptors");
        }
        let entry = entry.map_err(|_| "media_inherited_descriptors")?;
        let name = entry.file_name().to_bytes();
        if matches!(name, b"." | b"..") {
            continue;
        }
        let descriptor = std::str::from_utf8(name)
            .ok()
            .and_then(|name| name.parse::<i32>().ok())
            .ok_or("media_inherited_descriptors")?;
        seen |= match descriptor {
            0 => 1,
            1 => 2,
            2 => 4,
            3 => 8,
            fd if fd == directory_fd => 16,
            _ => return Err("media_inherited_descriptors"),
        };
    }
    if seen != 31 {
        return Err("media_inherited_descriptors");
    }
    Ok(())
}

fn bind_parent() -> Result<(), &'static str> {
    let stdin = io::stdin();
    let channel = stdin.as_fd();
    let parent = getppid();
    let peer =
        getsockopt(&channel, sockopt::PeerCredentials).map_err(|_| "media_parent_binding")?;
    // A forwarded descriptor carries its creator's old credentials. Never
    // bind that PID as though it identified our still-live direct launcher.
    if parent.as_raw() <= 0
        || peer.pid() != parent.as_raw()
        || peer.uid() != geteuid().as_raw()
        || peer.gid() != getegid().as_raw()
        || getsockopt(&channel, sockopt::SockType).map_err(|_| "media_parent_binding")?
            != SockType::Stream
        || !getsockname::<UnixAddr>(channel.as_raw_fd())
            .map_err(|_| "media_parent_binding")?
            .is_unnamed()
        || !getpeername::<UnixAddr>(channel.as_raw_fd())
            .map_err(|_| "media_parent_binding")?
            .is_unnamed()
    {
        return Err("media_parent_binding");
    }
    // Linux delivers this on the creating thread's death, even while the
    // worker is stopped. A second parent check closes death-before-install.
    prctl::set_pdeathsig(Signal::SIGKILL).map_err(|_| "media_parent_binding")?;
    if prctl::get_pdeathsig().map_err(|_| "media_parent_binding")? != Some(Signal::SIGKILL)
        || getppid() != parent
    {
        return Err("media_parent_binding");
    }
    Ok(())
}

fn condition(index: u8, op: SeccompCmpOp, value: u64) -> Result<SeccompCondition, &'static str> {
    SeccompCondition::new(index, SeccompCmpArgLen::Qword, op, value).map_err(|_| UNAVAILABLE)
}

fn rule(conditions: Vec<SeccompCondition>) -> Result<SeccompRule, &'static str> {
    SeccompRule::new(conditions).map_err(|_| UNAVAILABLE)
}

fn argument(index: u8, value: u64) -> Result<SeccompRule, &'static str> {
    rule(vec![condition(index, SeccompCmpOp::Eq, value)?])
}

fn program() -> Result<BpfProgram, &'static str> {
    let mut rules = BTreeMap::new();
    for syscall in [
        libc::SYS_brk,
        libc::SYS_munmap,
        libc::SYS_clock_gettime,
        libc::SYS_gettimeofday,
        libc::SYS_getpid,
        libc::SYS_gettid,
        libc::SYS_sched_yield,
        libc::SYS_rt_sigreturn,
        libc::SYS_close,
        libc::SYS_rt_sigaction,
        libc::SYS_rt_sigprocmask,
        libc::SYS_rt_sigtimedwait,
        libc::SYS_set_tid_address,
        libc::SYS_set_robust_list,
        libc::SYS_restart_syscall,
        libc::SYS_exit,
        libc::SYS_exit_group,
    ] {
        rules.insert(syscall, Vec::new());
    }
    // The verified backend at FD3 closes at exec. Only anonymous stdio socket /
    // pipe descriptors can subsequently be duplicated, never a regular executable.
    // No open, socket, recvmsg, memfd or file-writing path can introduce one.
    rules.insert(
        libc::SYS_execveat,
        vec![rule(vec![
            condition(0, SeccompCmpOp::Eq, 3)?,
            condition(4, SeccompCmpOp::Eq, libc::AT_EMPTY_PATH as u64)?,
        ])?],
    );
    rules.insert(
        libc::SYS_fcntl,
        vec![
            rule(vec![
                condition(0, SeccompCmpOp::Le, 2)?,
                condition(1, SeccompCmpOp::Eq, libc::F_DUPFD_CLOEXEC as u64)?,
                condition(2, SeccompCmpOp::Eq, 0)?,
            ])?,
            rule(vec![
                condition(0, SeccompCmpOp::Le, 7)?,
                condition(1, SeccompCmpOp::Eq, libc::F_SETFD as u64)?,
                condition(2, SeccompCmpOp::Eq, libc::FD_CLOEXEC as u64)?,
            ])?,
            rule(vec![
                condition(0, SeccompCmpOp::Le, 7)?,
                condition(1, SeccompCmpOp::Eq, libc::F_GETFL as u64)?,
            ])?,
        ],
    );
    rules.insert(
        libc::SYS_lseek,
        vec![rule(vec![condition(0, SeccompCmpOp::Le, 7)?])?],
    );
    let thread_flags = libc::CLONE_VM
        | libc::CLONE_FS
        | libc::CLONE_FILES
        | libc::CLONE_SIGHAND
        | libc::CLONE_THREAD
        | libc::CLONE_SYSVSEM
        | libc::CLONE_SETTLS
        | libc::CLONE_PARENT_SETTID
        | libc::CLONE_CHILD_CLEARTID
        | libc::CLONE_DETACHED;
    rules.insert(libc::SYS_clone, vec![argument(0, thread_flags as u64)?]);
    rules.insert(
        libc::SYS_tgkill,
        vec![argument(0, nix::unistd::getpid().as_raw() as u64)?],
    );
    rules.insert(
        libc::SYS_sched_getaffinity,
        vec![
            argument(0, 0)?,
            argument(0, nix::unistd::getpid().as_raw() as u64)?,
        ],
    );
    rules.insert(
        libc::SYS_prlimit64,
        vec![rule(vec![
            condition(0, SeccompCmpOp::Eq, 0)?,
            condition(2, SeccompCmpOp::Eq, 0)?,
        ])?],
    );
    rules.insert(
        libc::SYS_fstat,
        vec![rule(vec![condition(0, SeccompCmpOp::Le, 7)?])?],
    );
    rules.insert(
        libc::SYS_ioctl,
        vec![
            // Linux ioctl request numbers are 32 bits. libc exposes them as
            // unsigned long on GNU and as int on musl.
            rule(vec![
                condition(0, SeccompCmpOp::Le, 2)?,
                condition(1, SeccompCmpOp::Eq, u64::from(libc::TIOCGWINSZ as u32))?,
            ])?,
            rule(vec![
                condition(0, SeccompCmpOp::Le, 2)?,
                condition(1, SeccompCmpOp::Eq, u64::from(libc::TCGETS as u32))?,
            ])?,
        ],
    );
    // Full-width comparisons also reject high-bit aliases of an allowed FD.
    rules.insert(
        libc::SYS_read,
        vec![rule(vec![condition(0, SeccompCmpOp::Le, 7)?])?],
    );
    rules.insert(
        libc::SYS_write,
        vec![rule(vec![condition(0, SeccompCmpOp::Le, 7)?])?],
    );
    rules.insert(
        libc::SYS_writev,
        vec![rule(vec![condition(0, SeccompCmpOp::Le, 7)?])?],
    );
    rules.insert(libc::SYS_readv, vec![argument(0, 0)?]);
    rules.insert(
        libc::SYS_shutdown,
        vec![rule(vec![
            condition(0, SeccompCmpOp::Eq, 1)?,
            condition(1, SeccompCmpOp::Eq, libc::SHUT_WR as u64)?,
        ])?],
    );
    // No file-backed/shared memory or executable mappings, including an
    // inherited descriptor. Only exact same-process thread clones are allowed.
    rules.insert(
        libc::SYS_mmap,
        vec![rule(vec![
            condition(2, SeccompCmpOp::MaskedEq(libc::PROT_EXEC as u64), 0)?,
            condition(
                3,
                SeccompCmpOp::MaskedEq((libc::MAP_ANONYMOUS | libc::MAP_SHARED) as u64),
                libc::MAP_ANONYMOUS as u64,
            )?,
            condition(4, SeccompCmpOp::Eq, u64::MAX)?,
        ])?],
    );
    rules.insert(
        libc::SYS_mprotect,
        vec![rule(vec![condition(
            2,
            SeccompCmpOp::MaskedEq(libc::PROT_EXEC as u64),
            0,
        )?])?],
    );
    rules.insert(
        libc::SYS_mremap,
        vec![argument(3, 0)?, argument(3, libc::MREMAP_MAYMOVE as u64)?],
    );
    rules.insert(
        libc::SYS_madvise,
        vec![
            argument(2, libc::MADV_DONTNEED as u64)?,
            argument(2, libc::MADV_FREE as u64)?,
        ],
    );
    rules.insert(libc::SYS_futex, Vec::new());
    rules.insert(
        libc::SYS_getrusage,
        vec![
            argument(0, libc::RUSAGE_SELF as u64)?,
            argument(0, libc::RUSAGE_THREAD as u64)?,
        ],
    );
    rules.insert(
        libc::SYS_getrandom,
        vec![rule(vec![condition(1, SeccompCmpOp::Le, 256)?])?],
    );
    // Verification only. Neither limits nor no_new_privs can be relaxed.
    rules.insert(
        libc::SYS_prctl,
        vec![
            argument(0, libc::PR_GET_NO_NEW_PRIVS as u64)?,
            argument(0, libc::PR_SET_NAME as u64)?,
        ],
    );
    let arch =
        TargetArch::try_from(std::env::consts::ARCH).map_err(|_| "media_filter_unavailable")?;
    SeccompFilter::new(
        rules,
        SeccompAction::KillProcess,
        SeccompAction::Allow,
        arch,
    )
    .map_err(|_| "media_filter_unavailable")?
    .try_into()
    .map_err(|_| "media_filter_unavailable")
}

fn apply_checked() -> Result<(), &'static str> {
    if geteuid().is_root() {
        return Err("media_root_forbidden");
    }
    bind_parent()?;
    check_descriptors()?;
    let (soft, hard) = getrlimit(Resource::RLIMIT_AS).map_err(|_| "media_limits_unavailable")?;
    let hard = hard.min(ADDRESS_SPACE_BYTES);
    let soft = soft.min(hard);
    setrlimit(Resource::RLIMIT_AS, soft, hard).map_err(|_| "media_limits_unavailable")?;
    if getrlimit(Resource::RLIMIT_AS).map_err(|_| "media_limits_unavailable")? != (soft, hard) {
        return Err("media_limits_unavailable");
    }
    for (resource, maximum) in [
        (Resource::RLIMIT_NOFILE, 8),
        (Resource::RLIMIT_CPU, 2),
        (Resource::RLIMIT_NPROC, 32),
        (Resource::RLIMIT_FSIZE, 0),
        (Resource::RLIMIT_CORE, 0),
    ] {
        let (soft, hard) = getrlimit(resource).map_err(|_| "media_limits_unavailable")?;
        let hard = hard.min(maximum);
        let soft = soft.min(hard);
        setrlimit(resource, soft, hard).map_err(|_| "media_limits_unavailable")?;
        if getrlimit(resource).map_err(|_| "media_limits_unavailable")? != (soft, hard) {
            return Err("media_limits_unavailable");
        }
    }
    prctl::set_dumpable(false).map_err(|_| "media_limits_unavailable")?;
    if prctl::get_dumpable().map_err(|_| "media_limits_unavailable")? {
        return Err("media_limits_unavailable");
    }
    let filter = program()?;
    // Exact thread clones inherit this filter. Process creation remains denied.
    // Installation or synchronization failure never falls back to execution.
    seccompiler::apply_filter_all_threads(&filter).map_err(|_| "media_filter_install")?;
    if !prctl::get_no_new_privs().map_err(|_| "media_limits_unavailable")? {
        return Err("media_limits_unavailable");
    }
    Ok(())
}

pub(super) fn apply() -> Result<(), super::MediaError> {
    apply_checked().map_err(|code| super::MediaError::new(code, "isolate"))
}
