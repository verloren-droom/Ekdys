//! Linux's computation-only syscall boundary, installed before untrusted input.
//! No paths, filters or exceptions can be supplied by a plugin or its manifest.

#[cfg(any(
    target_arch = "aarch64",
    target_arch = "x86_64",
    target_arch = "riscv64"
))]
mod supported {
    use nix::{
        dir::Dir,
        fcntl::OFlag,
        libc,
        sys::{
            prctl,
            resource::{Resource, getrlimit, setrlimit},
            signal::Signal,
            socket::{SockType, UnixAddr, getpeername, getsockname, getsockopt, sockopt},
            stat::{Mode, SFlag, fstat, makedev},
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

    const UNAVAILABLE: &str = "worker_limits_unavailable";
    // Address space includes VM, Rust/C allocations, mappings and the stack.
    // This is a hard virtual-address bound, not a claim about physical RSS.
    const ADDRESS_SPACE_BYTES: u64 = 64 * 1024 * 1024;

    fn check_stdio() -> Result<(), &'static str> {
        let input = fstat(io::stdin().as_fd()).map_err(|_| UNAVAILABLE)?;
        let output = fstat(io::stdout().as_fd()).map_err(|_| UNAVAILABLE)?;
        let diagnostic = fstat(io::stderr().as_fd()).map_err(|_| UNAVAILABLE)?;
        // An allowed FD number is insufficient: stdin and stdout must name the
        // same anonymous endpoint, not two sockets with the same peer identity.
        // Linux's null character device (1:3) is the only diagnostic sink.
        if input.st_mode & SFlag::S_IFMT.bits() != SFlag::S_IFSOCK.bits()
            || output.st_mode & SFlag::S_IFMT.bits() != SFlag::S_IFSOCK.bits()
            || (input.st_dev, input.st_ino) != (output.st_dev, output.st_ino)
            || diagnostic.st_mode & SFlag::S_IFMT.bits() != SFlag::S_IFCHR.bits()
            || diagnostic.st_rdev != makedev(1, 3)
        {
            return Err(UNAVAILABLE);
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
        .map_err(|_| UNAVAILABLE)?;
        if fstatfs(&directory)
            .map_err(|_| UNAVAILABLE)?
            .filesystem_type()
            != PROC_SUPER_MAGIC
        {
            return Err(UNAVAILABLE);
        }
        let directory_fd = directory.as_raw_fd();
        if directory_fd < 3 {
            return Err(UNAVAILABLE);
        }
        let mut seen = 0;
        // Six expected entries: '.', '..', stdio and this temporary directory.
        // Never scan a numeric FD range, follow targets, or collect a snapshot.
        for (index, entry) in directory.into_iter().enumerate() {
            if index >= 6 {
                return Err(UNAVAILABLE);
            }
            let entry = entry.map_err(|_| UNAVAILABLE)?;
            let name = entry.file_name().to_bytes();
            if matches!(name, b"." | b"..") {
                continue;
            }
            let descriptor = std::str::from_utf8(name)
                .ok()
                .and_then(|name| name.parse::<i32>().ok())
                .ok_or(UNAVAILABLE)?;
            seen |= match descriptor {
                0 => 1,
                1 => 2,
                2 => 4,
                fd if fd == directory_fd => 8,
                _ => return Err(UNAVAILABLE),
            };
        }
        if seen != 15 {
            return Err(UNAVAILABLE);
        }
        Ok(())
    }

    fn bind_parent() -> Result<(), &'static str> {
        let stdin = io::stdin();
        let channel = stdin.as_fd();
        let parent = getppid();
        let peer = getsockopt(&channel, sockopt::PeerCredentials).map_err(|_| UNAVAILABLE)?;
        // A forwarded descriptor carries its creator's old credentials. Never
        // bind that PID as though it identified our still-live direct launcher.
        if parent.as_raw() <= 0
            || peer.pid() != parent.as_raw()
            || peer.uid() != geteuid().as_raw()
            || peer.gid() != getegid().as_raw()
            || getsockopt(&channel, sockopt::SockType).map_err(|_| UNAVAILABLE)? != SockType::Stream
            || !getsockname::<UnixAddr>(channel.as_raw_fd())
                .map_err(|_| UNAVAILABLE)?
                .is_unnamed()
            || !getpeername::<UnixAddr>(channel.as_raw_fd())
                .map_err(|_| UNAVAILABLE)?
                .is_unnamed()
        {
            return Err(UNAVAILABLE);
        }
        // Linux delivers this on the creating thread's death, even while the
        // worker is stopped. A second parent check closes death-before-install.
        prctl::set_pdeathsig(Signal::SIGKILL).map_err(|_| UNAVAILABLE)?;
        if prctl::get_pdeathsig().map_err(|_| UNAVAILABLE)? != Some(Signal::SIGKILL)
            || getppid() != parent
        {
            return Err(UNAVAILABLE);
        }
        Ok(())
    }

    fn condition(
        index: u8,
        op: SeccompCmpOp,
        value: u64,
    ) -> Result<SeccompCondition, &'static str> {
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
            libc::SYS_exit,
            libc::SYS_exit_group,
        ] {
            rules.insert(syscall, Vec::new());
        }
        // Full-width comparisons also reject high-bit aliases of an allowed FD.
        rules.insert(libc::SYS_read, vec![argument(0, 0)?]);
        rules.insert(libc::SYS_write, vec![argument(0, 1)?, argument(0, 2)?]);
        rules.insert(
            libc::SYS_shutdown,
            vec![rule(vec![
                condition(0, SeccompCmpOp::Eq, 1)?,
                condition(1, SeccompCmpOp::Eq, libc::SHUT_WR as u64)?,
            ])?],
        );
        // No file-backed/shared memory or executable mappings, including an
        // inherited descriptor. Accept both ABI encodings of the int -1 used
        // by libc for the unused descriptor in an anonymous mapping.
        rules.insert(
            libc::SYS_mmap,
            [u64::MAX, u64::from(u32::MAX)]
                .into_iter()
                .map(|anonymous_fd| {
                    rule(vec![
                        condition(2, SeccompCmpOp::MaskedEq(libc::PROT_EXEC as u64), 0)?,
                        condition(
                            3,
                            SeccompCmpOp::MaskedEq((libc::MAP_ANONYMOUS | libc::MAP_SHARED) as u64),
                            libc::MAP_ANONYMOUS as u64,
                        )?,
                        condition(4, SeccompCmpOp::Eq, anonymous_fd)?,
                    ])
                })
                .collect::<Result<Vec<_>, _>>()?,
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
        rules.insert(
            libc::SYS_futex,
            vec![rule(vec![condition(
                1,
                SeccompCmpOp::MaskedEq(libc::FUTEX_PRIVATE_FLAG as u64),
                libc::FUTEX_PRIVATE_FLAG as u64,
            )?])?],
        );
        rules.insert(
            libc::SYS_getrandom,
            vec![rule(vec![condition(1, SeccompCmpOp::Le, 256)?])?],
        );
        // Verification only. Neither limits nor no_new_privs can be relaxed.
        rules.insert(
            libc::SYS_prctl,
            vec![argument(0, libc::PR_GET_NO_NEW_PRIVS as u64)?],
        );
        let arch = TargetArch::try_from(std::env::consts::ARCH).map_err(|_| UNAVAILABLE)?;
        SeccompFilter::new(
            rules,
            SeccompAction::KillProcess,
            SeccompAction::Allow,
            arch,
        )
        .map_err(|_| UNAVAILABLE)?
        .try_into()
        .map_err(|_| UNAVAILABLE)
    }

    pub(super) fn apply() -> Result<(), &'static str> {
        bind_parent()?;
        check_descriptors()?;
        let (soft, hard) = getrlimit(Resource::RLIMIT_AS).map_err(|_| UNAVAILABLE)?;
        let hard = hard.min(ADDRESS_SPACE_BYTES);
        let soft = soft.min(hard);
        setrlimit(Resource::RLIMIT_AS, soft, hard).map_err(|_| UNAVAILABLE)?;
        if getrlimit(Resource::RLIMIT_AS).map_err(|_| UNAVAILABLE)? != (soft, hard) {
            return Err(UNAVAILABLE);
        }
        prctl::set_dumpable(false).map_err(|_| UNAVAILABLE)?;
        if prctl::get_dumpable().map_err(|_| UNAVAILABLE)? {
            return Err(UNAVAILABLE);
        }
        let filter = program()?;
        // TSYNC covers existing threads too; clone/clone3/fork/exec are absent.
        // Installation or synchronization failure never falls back to execution.
        seccompiler::apply_filter_all_threads(&filter).map_err(|_| UNAVAILABLE)?;
        if !prctl::get_no_new_privs().map_err(|_| UNAVAILABLE)? {
            return Err(UNAVAILABLE);
        }
        Ok(())
    }
}

pub(super) fn apply() -> Result<(), &'static str> {
    #[cfg(any(
        target_arch = "aarch64",
        target_arch = "x86_64",
        target_arch = "riscv64"
    ))]
    {
        supported::apply()
    }
    #[cfg(not(any(
        target_arch = "aarch64",
        target_arch = "x86_64",
        target_arch = "riscv64"
    )))]
    {
        Err("worker_limits_unavailable")
    }
}
