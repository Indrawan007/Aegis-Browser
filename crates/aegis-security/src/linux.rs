//! The sandbox of Linux: a filter for system calls.

use std::collections::BTreeMap;
use std::fs::File;
use std::io;
use std::net::UdpSocket;

use rustix::process::{Resource, Rlimit, Signal, getrlimit, setrlimit};
use seccompiler::{
    BackendError, BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition,
    SeccompFilter, SeccompRule,
};

use crate::{ResourceLimits, SandboxEnforcer, SandboxError, SandboxProfile};

/// Restricts the calling process with `no_new_privs`, seccomp, and resource
/// limits. This cannot be undone.
///
/// A renderer keeps standard input and output, over which it talks to the
/// browser, and standard error. Everything else fails with "permission denied":
/// opening files, connecting, starting processes, looking at other processes,
/// and using files that were open before. New memory cannot be executed.
///
/// The [`ResourceLimits`] are enforced here: an invalid value (any limit is
/// zero) makes [`SandboxEnforcer::apply`] fail closed.
#[derive(Clone, Copy, Debug)]
pub struct LinuxSandbox {
    limits: ResourceLimits,
}

impl LinuxSandbox {
    /// A sandbox that enforces the given resource limits.
    #[must_use]
    pub const fn new(limits: ResourceLimits) -> Self {
        Self { limits }
    }
}

impl Default for LinuxSandbox {
    fn default() -> Self {
        Self {
            limits: ResourceLimits::default(),
        }
    }
}

impl SandboxEnforcer for LinuxSandbox {
    /// Applies to all threads, also to new ones.
    fn apply(&self, profile: SandboxProfile) -> Result<(), SandboxError> {
        if profile != SandboxProfile::Renderer {
            return Err(SandboxError::Unsupported { profile });
        }
        let failed = |step: &str, error: &dyn std::fmt::Display| SandboxError::SetupFailed {
            profile,
            reason: format!("{step}: {error}"),
        };
        if !self.limits.is_valid() {
            return Err(SandboxError::SetupFailed {
                profile,
                reason: "resource limits: a limit is zero".to_owned(),
            });
        }
        rustix::process::set_parent_process_death_signal(Some(Signal::KILL))
            .map_err(|error| failed("death signal", &error))?;
        // A core dump would write what the page contains to the disk.
        limit(Resource::Core, 0).map_err(|error| failed("core limit", &error))?;
        limit(Resource::As, self.limits.max_address_space_bytes)
            .map_err(|error| failed("memory limit", &error))?;
        // The last one denies further filters.
        for filter in [old_threads_filter(), renderer_filter()] {
            let filter = filter.map_err(|error| failed("filter", &error))?;
            seccompiler::apply_filter_all_threads(&filter)
                .map_err(|error| failed("seccomp", &error))?;
        }
        check().map_err(|error| failed("check", &error))
    }
}

fn limit(resource: Resource, value: u64) -> rustix::io::Result<()> {
    let old = getrlimit(resource);
    let value = Some(old.maximum.map_or(value, |maximum| maximum.min(value)));
    let new = Rlimit {
        current: value,
        maximum: value,
    };
    setrlimit(resource, new)
}

/// Say that `clone3` does not exist, as filters cannot see its flags. The C
/// library then uses `clone`.
fn old_threads_filter() -> Result<BpfProgram, BackendError> {
    SeccompFilter::new(
        BTreeMap::from([(libc::SYS_clone3, Vec::new())]),
        SeccompAction::Allow,
        SeccompAction::Errno(libc::ENOSYS.unsigned_abs()),
        std::env::consts::ARCH.try_into()?,
    )?
    .try_into()
}

/// The system calls that a renderer needs. What is not in this list fails.
fn renderer_filter() -> Result<BpfProgram, BackendError> {
    let argument = |index, operator, value: libc::c_int| {
        // The kernel only looks at the lower half of these arguments.
        SeccompCondition::new(index, SeccompCmpArgLen::Dword, operator, value as u64)
    };
    let equals = |index, value| argument(index, SeccompCmpOp::Eq, value);
    let has_bits = |index, mask: libc::c_int, value| {
        argument(index, SeccompCmpOp::MaskedEq(mask as u64), value)
    };
    // One of the rules must match, with all of its conditions.
    let rule = |conditions| SeccompRule::new(conditions);
    let not_executable = || has_bits(2, libc::PROT_EXEC, 0);

    let mut rules: BTreeMap<i64, Vec<SeccompRule>> = [
        // Memory
        libc::SYS_brk,
        libc::SYS_madvise,
        libc::SYS_mremap,
        libc::SYS_munmap,
        // Time and random numbers
        libc::SYS_clock_getres,
        libc::SYS_clock_gettime,
        libc::SYS_clock_nanosleep,
        libc::SYS_getrandom,
        libc::SYS_gettimeofday,
        libc::SYS_nanosleep,
        // Threads. The other filter decides about `clone3`.
        libc::SYS_clone3,
        libc::SYS_exit,
        libc::SYS_exit_group,
        libc::SYS_futex,
        libc::SYS_getpid,
        libc::SYS_gettid,
        libc::SYS_restart_syscall,
        libc::SYS_rseq,
        libc::SYS_sched_getaffinity,
        libc::SYS_sched_yield,
        libc::SYS_set_robust_list,
        // Signals of the process itself, for messages about crashes
        libc::SYS_rt_sigaction,
        libc::SYS_rt_sigprocmask,
        libc::SYS_rt_sigreturn,
        libc::SYS_sigaltstack,
        // Files that are open; without the rules below, they are useless
        libc::SYS_close,
    ]
    .into_iter()
    .map(|call| (call, Vec::new()))
    .collect();

    let output = || -> Result<Vec<SeccompRule>, BackendError> {
        Ok(vec![
            rule(vec![equals(0, libc::STDOUT_FILENO)?])?,
            rule(vec![equals(0, libc::STDERR_FILENO)?])?,
        ])
    };
    rules.insert(
        libc::SYS_read,
        vec![rule(vec![equals(0, libc::STDIN_FILENO)?])?],
    );
    rules.insert(libc::SYS_write, output()?);
    rules.insert(libc::SYS_writev, output()?);
    rules.insert(
        libc::SYS_mmap,
        vec![rule(vec![
            not_executable()?,
            has_bits(3, libc::MAP_ANONYMOUS, libc::MAP_ANONYMOUS)?,
        ])?],
    );
    rules.insert(libc::SYS_mprotect, vec![rule(vec![not_executable()?])?]);
    // Drawings need a large stack, and thus a thread. Without the first flag this
    // starts a process; the others are for namespaces.
    let namespaces = libc::CLONE_NEWCGROUP
        | libc::CLONE_NEWIPC
        | libc::CLONE_NEWNET
        | libc::CLONE_NEWNS
        | libc::CLONE_NEWPID
        | libc::CLONE_NEWUSER
        | libc::CLONE_NEWUTS;
    let thread = has_bits(0, libc::CLONE_THREAD | namespaces, libc::CLONE_THREAD)?;
    rules.insert(libc::SYS_clone, vec![rule(vec![thread])?]);
    // `abort` sends a signal to its own process.
    let own_id = std::process::id().cast_signed();
    rules.insert(libc::SYS_tgkill, vec![rule(vec![equals(0, own_id)?])?]);

    SeccompFilter::new(
        rules,
        SeccompAction::Errno(libc::EPERM.unsigned_abs()),
        SeccompAction::Allow,
        std::env::consts::ARCH.try_into()?,
    )?
    .try_into()
}

/// Do not trust that the kernel did what it said.
fn check() -> io::Result<()> {
    let is_denied = |result: io::Result<()>| {
        result.is_err_and(|error| error.kind() == io::ErrorKind::PermissionDenied)
    };
    if !is_denied(File::open("/dev/null").map(drop)) {
        return Err(io::Error::other("files can still be opened"));
    }
    if !is_denied(UdpSocket::bind("127.0.0.1:0").map(drop)) {
        return Err(io::Error::other("the network can still be used"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_without_a_filter_are_refused() {
        for profile in [SandboxProfile::Network, SandboxProfile::Gpu] {
            assert_eq!(
                LinuxSandbox::default().apply(profile),
                Err(SandboxError::Unsupported { profile })
            );
        }
    }

    #[test]
    fn invalid_limits_are_refused() {
        let limits = ResourceLimits {
            max_address_space_bytes: 0,
        };
        assert!(matches!(
            LinuxSandbox::new(limits).apply(SandboxProfile::Renderer),
            Err(SandboxError::SetupFailed { .. })
        ));
    }
}
