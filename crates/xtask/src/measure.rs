//! Running a command and measuring it: wall time, CPU of its whole process tree, peak memory.
//!
//! Windows runs the command in a Job Object, as `scripts/bench/bench.py` did: CPU and peak
//! commit are exact for every process in the tree, and peak working set is the main process's,
//! read from its handle after it exits. Unix waits for the child with `wait4`, whose usage
//! covers the child and every descendant it waited for: exact CPU and the largest RSS among
//! them. Peak commit has no Unix counterpart and is `None` there.

use std::path::Path;
use std::time::Duration;

/// One measured run.
#[derive(Debug, Clone)]
pub struct Run {
    pub stdout: String,
    pub code: i32,
    pub wall_ms: f64,
    pub cpu_ms: f64,
    pub peak_rss_mb: f64,
    pub peak_commit_mb: Option<f64>,
    /// Processes the run started, the command itself included (Windows); 1 elsewhere.
    pub procs: u32,
}

/// Environment every measured command gets on top of this process's: no update check and no
/// telemetry, so the network never enters a timing.
pub const ENV: [(&str, &str); 2] = [("DO_NOT_TRACK", "1"), ("CODEGRAPHV_NO_UPDATE_CHECK", "1")];

/// How long one command may run before it is killed and reported as failed.
pub const TIMEOUT: Duration = Duration::from_secs(1800);

/// Runs `program args` in `cwd` with stdin and stderr closed and stdout captured. A run past
/// `timeout` is killed and returned as [`std::io::ErrorKind::TimedOut`].
pub fn measure(
    program: &Path,
    args: &[&str],
    cwd: &Path,
    timeout: Duration,
) -> std::io::Result<Run> {
    let mut command = std::process::Command::new(program);
    command
        .args(args)
        .current_dir(cwd)
        .envs(ENV)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let m = platform::measure(command, Pipe::Stdout, timeout, &mut |_| {})?;
    Ok(Run {
        stdout: String::from_utf8_lossy(&m.output).into_owned(),
        code: m.code,
        wall_ms: m.wall_ms,
        cpu_ms: m.cpu_ms,
        peak_rss_mb: m.peak_rss_mb,
        peak_commit_mb: m.peak_commit_mb,
        procs: m.procs,
    })
}

/// The command's own process, without what it started: what the former
/// `scripts/bench/proc_measure.py` read, and what the index gates compare. Windows reads the
/// process handle (`GetProcessTimes`, peak commit as `PeakPagefileUsage`, peak working set). Unix
/// has only `wait4`'s usage, which also covers the descendants the command waited for; peak commit
/// and working set are both its largest RSS there.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Main {
    pub cpu_ms: f64,
    pub peak_commit_mb: f64,
    pub peak_ws_mb: f64,
}

/// One run of an index gate: stdout discarded, stderr kept for the failure message.
#[derive(Debug, Clone)]
pub struct Gated {
    pub code: i32,
    pub wall_ms: f64,
    pub stderr: String,
    pub main: Main,
}

/// Runs `program args` in `cwd` as the index gates do: stdin and stdout closed, stderr
/// captured, [`ENV`] and then `env` added to this process's environment. A run past `timeout`
/// is killed, its whole tree with it, and returned as [`std::io::ErrorKind::TimedOut`].
pub fn measure_main(
    program: &Path,
    args: &[&str],
    cwd: &Path,
    env: &[(String, String)],
    timeout: Duration,
) -> std::io::Result<Gated> {
    measure_main_with(program, args, cwd, env, timeout, &mut |_| {})
}

/// [`measure_main`], calling `on_spawn` with the command's process id once it runs (on
/// Windows, once it is resumed), so the caller can watch the process while it lives.
pub fn measure_main_with(
    program: &Path,
    args: &[&str],
    cwd: &Path,
    env: &[(String, String)],
    timeout: Duration,
    on_spawn: &mut dyn FnMut(u32),
) -> std::io::Result<Gated> {
    let mut command = std::process::Command::new(program);
    command
        .args(args)
        .current_dir(cwd)
        .envs(ENV)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    let m = platform::measure(command, Pipe::Stderr, timeout, on_spawn)?;
    Ok(Gated {
        code: m.code,
        wall_ms: m.wall_ms,
        stderr: String::from_utf8_lossy(&m.output).into_owned(),
        main: m.main,
    })
}

/// The one output a run captures; the other is closed.
#[derive(Clone, Copy)]
enum Pipe {
    Stdout,
    Stderr,
}

/// What the platform layer measured: the captured output, the tree's numbers and the main
/// process's.
struct Measured {
    output: Vec<u8>,
    code: i32,
    wall_ms: f64,
    cpu_ms: f64,
    peak_rss_mb: f64,
    peak_commit_mb: Option<f64>,
    procs: u32,
    main: Main,
}

/// The captured output of a child spawned with that pipe.
fn take(child: &mut std::process::Child, pipe: Pipe) -> Box<dyn std::io::Read + Send> {
    match pipe {
        Pipe::Stdout => Box::new(child.stdout.take().expect("stdout is piped")),
        Pipe::Stderr => Box::new(child.stderr.take().expect("stderr is piped")),
    }
}

/// Reads a child's output to its end on a thread, so a full pipe never stalls the child.
fn drain(mut pipe: Box<dyn std::io::Read + Send>) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.read_to_end(&mut bytes);
        let _ = sender.send(bytes);
    });
    receiver
}

/// The drained output, waited for until `deadline`. Past it, `kill` ends whatever still holds
/// the pipe (a descendant can outlive the command) and the run is a timeout.
fn collect(
    output: std::sync::mpsc::Receiver<Vec<u8>>,
    deadline: std::time::Instant,
    kill: impl FnOnce(),
) -> std::io::Result<Vec<u8>> {
    let left = deadline.saturating_duration_since(std::time::Instant::now());
    match output.recv_timeout(left) {
        Ok(bytes) => Ok(bytes),
        Err(_) => {
            kill();
            let _ = output.recv();
            Err(timed_out())
        }
    }
}

fn timed_out() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        "the command ran past its timeout and was killed",
    )
}

#[cfg(windows)]
mod platform {
    use super::{collect, drain, take, timed_out, Main, Measured, Pipe};
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, WAIT_TIMEOUT};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation,
        JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
        TerminateJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, WaitForSingleObject, CREATE_SUSPENDED,
    };

    // Resumes every thread of a process. Undocumented but long stable; scripts/bench/bench.py,
    // which produced the v0.0.13 baseline, resumed its suspended child the same way. It is needed
    // because std closes the main thread's handle, so `ResumeThread` has nothing to take.
    #[link(name = "ntdll")]
    extern "system" {
        fn NtResumeProcess(process: HANDLE) -> i32;
    }

    /// A job handle closed on every path; with kill-on-close, nothing in it outlives the run.
    struct Job(HANDLE);
    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: a handle this struct owns, closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    fn last_error(what: &str) -> std::io::Error {
        let error = std::io::Error::last_os_error();
        std::io::Error::new(error.kind(), format!("{what}: {error}"))
    }

    fn size_of<T>() -> u32 {
        std::mem::size_of::<T>() as u32
    }

    pub fn measure(
        mut command: std::process::Command,
        pipe: Pipe,
        timeout: Duration,
        on_spawn: &mut dyn FnMut(u32),
    ) -> std::io::Result<Measured> {
        // SAFETY: plain Win32 calls on handles owned here; every struct is zero-initialized POD
        // passed with its own size.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Err(last_error("CreateJobObjectW"));
            }
            let job = Job(job);
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let limits_ptr = &limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION;
            if SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                limits_ptr.cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>(),
            ) == 0
            {
                return Err(last_error("SetInformationJobObject"));
            }
            let started = Instant::now();
            let mut child = command.creation_flags(CREATE_SUSPENDED).spawn()?;
            let process = child.as_raw_handle() as HANDLE;
            if AssignProcessToJobObject(job.0, process) == 0 {
                let error = last_error("AssignProcessToJobObject");
                let _ = child.kill();
                return Err(error);
            }
            let output = drain(take(&mut child, pipe));
            if NtResumeProcess(process) < 0 {
                TerminateJobObject(job.0, 1);
                return Err(std::io::Error::other("NtResumeProcess failed"));
            }
            on_spawn(child.id());
            let deadline = started + timeout;
            let millis = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
            if WaitForSingleObject(process, millis) == WAIT_TIMEOUT {
                TerminateJobObject(job.0, 1);
                let _ = output.recv();
                return Err(timed_out());
            }
            let output = collect(output, deadline, || {
                TerminateJobObject(job.0, 1);
            })?;
            let wall_ms = started.elapsed().as_secs_f64() * 1000.0;
            let code = child.wait()?.code().unwrap_or(-1);

            let mut accounting: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
            let accounting_ptr = &mut accounting as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION;
            if QueryInformationJobObject(
                job.0,
                JobObjectBasicAccountingInformation,
                accounting_ptr.cast(),
                size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>(),
                std::ptr::null_mut(),
            ) == 0
            {
                return Err(last_error("QueryInformationJobObject(accounting)"));
            }
            let mut extended: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            let extended_ptr = &mut extended as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION;
            if QueryInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                extended_ptr.cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>(),
                std::ptr::null_mut(),
            ) == 0
            {
                return Err(last_error("QueryInformationJobObject(limits)"));
            }
            let mut counters: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
            counters.cb = size_of::<PROCESS_MEMORY_COUNTERS>();
            if GetProcessMemoryInfo(process, &mut counters, counters.cb) == 0 {
                return Err(last_error("GetProcessMemoryInfo"));
            }
            let mut times: [FILETIME; 4] = std::mem::zeroed();
            let [created, exited, kernel, user] = &mut times;
            if GetProcessTimes(process, created, exited, kernel, user) == 0 {
                return Err(last_error("GetProcessTimes"));
            }
            // 100-nanosecond units.
            let ticks = |t: &FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
            const MB: f64 = 1024.0 * 1024.0;
            Ok(Measured {
                output,
                code,
                wall_ms,
                cpu_ms: (accounting.TotalUserTime + accounting.TotalKernelTime) as f64 / 10_000.0,
                peak_rss_mb: counters.PeakWorkingSetSize as f64 / MB,
                peak_commit_mb: Some(extended.PeakJobMemoryUsed as f64 / MB),
                procs: accounting.TotalProcesses,
                main: Main {
                    cpu_ms: (ticks(&times[2]) + ticks(&times[3])) as f64 / 10_000.0,
                    peak_commit_mb: counters.PeakPagefileUsage as f64 / MB,
                    peak_ws_mb: counters.PeakWorkingSetSize as f64 / MB,
                },
            })
        }
    }
}

#[cfg(unix)]
mod platform {
    use super::{collect, drain, take, timed_out, Main, Measured, Pipe};
    use std::os::unix::process::CommandExt;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// Kills the command's whole process group: the command and every descendant that stayed in
    /// it, so none keeps the output pipe open.
    fn kill_group(pid: libc::pid_t) {
        // SAFETY: signals the process group this module created for the command.
        unsafe { libc::kill(-pid, libc::SIGKILL) };
    }

    pub fn measure(
        mut command: std::process::Command,
        pipe: Pipe,
        timeout: Duration,
        on_spawn: &mut dyn FnMut(u32),
    ) -> std::io::Result<Measured> {
        // Its own process group, so a timeout can end the tree and not only the command.
        command.process_group(0);
        let started = Instant::now();
        let deadline = started + timeout;
        let mut child = command.spawn()?;
        let pid = child.id() as libc::pid_t;
        let output = drain(take(&mut child, pipe));
        on_spawn(child.id());
        // Kills the tree past the timeout; told to stand down once the command is reaped.
        let (done, stand_down) = std::sync::mpsc::channel::<()>();
        let killed = Arc::new(AtomicBool::new(false));
        let watchdog = {
            let killed = killed.clone();
            std::thread::spawn(move || {
                if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) =
                    stand_down.recv_timeout(timeout)
                {
                    killed.store(true, Ordering::SeqCst);
                    kill_group(pid);
                }
            })
        };
        let mut status = 0;
        // SAFETY: zeroed rusage is valid; wait4 fills it for this child alone.
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        let waited = loop {
            // SAFETY: waits for the child spawned above; std never reaps it, since `child.wait`
            // is not called.
            let r = unsafe { libc::wait4(pid, &mut status, 0, &mut usage) };
            if r == -1 {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                break Err(error);
            }
            break Ok(());
        };
        let _ = done.send(());
        let _ = watchdog.join();
        let output = collect(output, deadline, || kill_group(pid));
        let wall_ms = started.elapsed().as_secs_f64() * 1000.0;
        waited?;
        if killed.load(Ordering::SeqCst) {
            return Err(timed_out());
        }
        let output = output?;
        // Like Python's returncode: the exit status, or minus the signal that ended it.
        let code = if libc::WIFEXITED(status) {
            libc::WEXITSTATUS(status)
        } else {
            -libc::WTERMSIG(status)
        };
        let seconds = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
        // Linux reports ru_maxrss in KiB, macOS in bytes.
        let peak_rss_mb = if cfg!(target_os = "macos") {
            usage.ru_maxrss as f64 / (1024.0 * 1024.0)
        } else {
            usage.ru_maxrss as f64 / 1024.0
        };
        let cpu_ms = (seconds(usage.ru_utime) + seconds(usage.ru_stime)) * 1000.0;
        Ok(Measured {
            output,
            code,
            wall_ms,
            cpu_ms,
            peak_rss_mb,
            peak_commit_mb: None,
            procs: 1,
            main: Main {
                cpu_ms,
                peak_commit_mb: peak_rss_mb,
                peak_ws_mb: peak_rss_mb,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shell that starts a second shell, which prints: the grandchild's output must arrive and
    /// the tree must be accounted for.
    fn nested_echo() -> (std::path::PathBuf, Vec<&'static str>) {
        if cfg!(windows) {
            // Separate arguments: one quoted string would reach the inner shell with its quote.
            ("cmd".into(), vec!["/C", "cmd", "/C", "echo", "nested"])
        } else {
            ("sh".into(), vec!["-c", "sh -c 'echo nested'"])
        }
    }

    #[test]
    fn a_grandchild_is_measured_with_its_parent() {
        let (program, args) = nested_echo();
        let dir = tempfile::tempdir().unwrap();
        let run = measure(&program, &args, dir.path(), Duration::from_secs(60)).unwrap();
        assert_eq!(run.code, 0);
        assert_eq!(run.stdout.trim(), "nested");
        assert!(run.wall_ms > 0.0);
        assert!(run.cpu_ms >= 0.0);
        assert!(run.peak_rss_mb > 0.0, "{run:?}");
        if cfg!(windows) {
            assert!(run.procs >= 2, "both shells run in the job: {run:?}");
            assert!(run.peak_commit_mb.is_some_and(|c| c > 0.0), "{run:?}");
        } else {
            assert_eq!(run.procs, 1);
            assert!(run.peak_commit_mb.is_none());
        }
    }

    /// A gate's measuring of `program args`, with a 60 s timeout and no extra environment.
    fn gated(program: &str, args: &[&str]) -> Gated {
        let dir = tempfile::tempdir().unwrap();
        measure_main(
            Path::new(program),
            args,
            dir.path(),
            &[],
            Duration::from_secs(60),
        )
        .unwrap()
    }

    /// A shell command line that keeps its shell busy for a moment.
    /// Long enough to span many CPU-time ticks: Windows counts CPU time in 15.6 ms ticks, so a
    /// burn shorter than one reads 0.
    fn busy_loop() -> (&'static str, Vec<&'static str>) {
        if cfg!(windows) {
            ("cmd", vec!["/C", "for /L %i in (1,1,3000000) do @rem"])
        } else {
            (
                "sh",
                vec!["-c", "i=0; while [ $i -lt 300000 ]; do i=$((i+1)); done"],
            )
        }
    }

    #[test]
    fn cpu_burned_in_the_main_process_is_counted_as_its_own() {
        let (program, args) = busy_loop();
        let run = gated(program, &args);
        assert_eq!(run.code, 0, "{run:?}");
        assert!(run.main.cpu_ms > 0.0, "{run:?}");
        assert!(run.main.peak_commit_mb > 0.0, "{run:?}");
        assert!(run.main.peak_ws_mb > 0.0, "{run:?}");
    }

    #[cfg(windows)]
    #[test]
    fn cpu_burned_in_a_grandchild_is_not_the_main_process_s() {
        // Windows counts CPU time in 15.6 ms ticks, and starting the outer `cmd` alone has cost
        // two (31.25 ms). Run 48373956340 read main 31.25 ms against a tree of 93.75 ms, so the
        // inner `cmd` and 300,000 iterations took about 62 ms, the loop an estimated 16-60 ms of it.
        // 9,000,000 iterations should put the tree near 0.5-1.9 s: at least 2.5x both the floor
        // and four times the main process's start-up.
        let dir = tempfile::tempdir().unwrap();
        let args = ["/C", "cmd", "/C", "for /L %i in (1,1,9000000) do @rem"];
        let program = Path::new("cmd");
        let tree = measure(program, &args, dir.path(), Duration::from_secs(60)).unwrap();
        let main = measure_main(program, &args, dir.path(), &[], Duration::from_secs(60)).unwrap();
        assert!(tree.cpu_ms > 200.0, "the loop burns CPU: {tree:?}");
        assert!(main.main.cpu_ms < tree.cpu_ms / 4.0, "{main:?} vs {tree:?}");
    }

    #[test]
    fn a_gate_captures_stderr_and_discards_stdout() {
        let (program, args): (&str, Vec<&str>) = if cfg!(windows) {
            ("cmd", vec!["/C", "echo out& echo err 1>&2& exit 3"])
        } else {
            ("sh", vec!["-c", "echo out; echo err >&2; exit 3"])
        };
        let run = gated(program, &args);
        assert_eq!(run.code, 3);
        assert_eq!(run.stderr.trim(), "err", "{run:?}");
    }

    #[test]
    fn a_gate_s_environment_reaches_the_command_over_the_benchmark_s() {
        let dir = tempfile::tempdir().unwrap();
        let (program, args): (&str, Vec<&str>) = if cfg!(windows) {
            ("cmd", vec!["/C", "echo %CG_GATE_TEST% %DO_NOT_TRACK% 1>&2"])
        } else {
            ("sh", vec!["-c", "echo $CG_GATE_TEST $DO_NOT_TRACK >&2"])
        };
        let env = [
            ("CG_GATE_TEST".to_string(), "a=b".to_string()),
            ("DO_NOT_TRACK".to_string(), "0".to_string()),
        ];
        let run = measure_main(
            Path::new(program),
            &args,
            dir.path(),
            &env,
            Duration::from_secs(60),
        )
        .unwrap();
        assert_eq!(run.stderr.trim(), "a=b 0");
    }

    #[test]
    fn a_descendant_holding_stderr_past_the_timeout_is_killed() {
        let dir = tempfile::tempdir().unwrap();
        let (program, args): (&str, Vec<&str>) = if cfg!(windows) {
            (
                "cmd",
                vec!["/C", "start", "/b", "ping", "-n", "30", "127.0.0.1"],
            )
        } else {
            ("sh", vec!["-c", "sleep 30 & echo started >&2"])
        };
        let started = std::time::Instant::now();
        let error = measure_main(
            Path::new(program),
            &args,
            dir.path(),
            &[],
            Duration::from_secs(2),
        )
        .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "killed, not waited out"
        );
    }

    #[test]
    fn the_exit_code_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let (program, args): (&str, Vec<&str>) = if cfg!(windows) {
            ("cmd", vec!["/C", "exit 3"])
        } else {
            ("sh", vec!["-c", "exit 3"])
        };
        let run = measure(
            Path::new(program),
            &args,
            dir.path(),
            Duration::from_secs(60),
        )
        .unwrap();
        assert_eq!(run.code, 3);
    }

    #[test]
    fn the_benchmark_environment_reaches_the_command() {
        let dir = tempfile::tempdir().unwrap();
        let (program, args): (&str, Vec<&str>) = if cfg!(windows) {
            ("cmd", vec!["/C", "echo %CODEGRAPHV_NO_UPDATE_CHECK%"])
        } else {
            ("sh", vec!["-c", "echo $CODEGRAPHV_NO_UPDATE_CHECK"])
        };
        let run = measure(
            Path::new(program),
            &args,
            dir.path(),
            Duration::from_secs(60),
        )
        .unwrap();
        assert_eq!(run.stdout.trim(), "1");
    }

    /// Runs a command expected to time out after 2 s and checks it was killed, not waited out.
    fn assert_killed_at_deadline(program: &str, args: &[&str]) {
        let dir = tempfile::tempdir().unwrap();
        let started = std::time::Instant::now();
        let error =
            measure(Path::new(program), args, dir.path(), Duration::from_secs(2)).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "killed, not waited out"
        );
    }

    #[test]
    fn a_command_tree_past_its_timeout_is_killed() {
        // The sleeper is a child of the shell, not the shell itself.
        if cfg!(windows) {
            assert_killed_at_deadline("cmd", &["/C", "ping", "-n", "30", "127.0.0.1"]);
        } else {
            assert_killed_at_deadline("sh", &["-c", "sleep 30; true"]);
        }
    }

    #[test]
    fn a_descendant_holding_the_output_past_the_timeout_is_killed() {
        // The command exits at once; what it started keeps the output pipe open.
        if cfg!(windows) {
            assert_killed_at_deadline(
                "cmd",
                &["/C", "start", "/b", "ping", "-n", "30", "127.0.0.1"],
            );
        } else {
            assert_killed_at_deadline("sh", &["-c", "sleep 30 & echo started"]);
        }
    }
}
