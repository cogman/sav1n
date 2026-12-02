use std::collections::HashSet;
use std::future::Future;
use std::io;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Output};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tokio::process::{Child, Command};
use tokio::sync::Notify;
use tokio::task::JoinError;

const GRACEFUL_TIMEOUT: Duration = Duration::from_secs(5);

static ACTIVE_CHILDREN: LazyLock<Mutex<HashSet<u32>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));
static TEMP_DIRS: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

pub struct TrackedChild {
    child: Option<Child>,
    pid: Option<u32>,
}

impl TrackedChild {
    pub fn spawn(mut command: Command) -> io::Result<Self> {
        #[cfg(unix)]
        command.process_group(0);
        command.kill_on_drop(true);
        let mut children = ACTIVE_CHILDREN.lock().unwrap();
        if is_shutting_down() {
            return Err(io::Error::other("shutdown in progress"));
        }
        let child = command.spawn()?;
        let pid = child.id();
        if let Some(pid) = pid {
            children.insert(pid);
        }
        Ok(TrackedChild {
            child: Some(child),
            pid,
        })
    }

    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        let status = self
            .child
            .as_mut()
            .expect("child was already collected")
            .wait()
            .await?;
        self.unregister();
        Ok(status)
    }

    fn unregister(&mut self) {
        if let Some(pid) = self.pid.take() {
            ACTIVE_CHILDREN.lock().unwrap().remove(&pid);
        }
    }

    pub async fn wait_with_output(mut self) -> io::Result<Output> {
        self.child
            .take()
            .expect("child was already collected")
            .wait_with_output()
            .await
    }
}

impl Deref for TrackedChild {
    type Target = Child;

    fn deref(&self) -> &Child {
        self.child.as_ref().expect("child was already collected")
    }
}

impl DerefMut for TrackedChild {
    fn deref_mut(&mut self) -> &mut Child {
        self.child.as_mut().expect("child was already collected")
    }
}

impl Drop for TrackedChild {
    fn drop(&mut self) {
        self.unregister();
    }
}

pub async fn run(pipeline: impl Future<Output = Result<(), JoinError>> + Send + 'static) {
    let panicked = Arc::new(Notify::new());
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new({
        let panicked = panicked.clone();
        move |info| {
            if !is_shutting_down() {
                default_hook(info);
                panicked.notify_one();
            }
        }
    }));

    let (signal, exit_code) = tokio::select! {
        biased;
        _ = panicked.notified() => (None, 1),
        (name, code) = wait_for_signal() => (Some(name), code),
        result = async { tokio::spawn(pipeline).await } => match result {
            Ok(Ok(())) => return,
            Ok(Err(_)) | Err(_) => (None, 1),
        },
    };

    begin_shutdown();
    if let Some(name) = signal {
        eprintln!("Received {name}, stopping encoders and cleaning up temporary files");
    } else {
        eprintln!("Stopping encoders and cleaning up temporary files");
    }
    stop_and_exit(exit_code).await;
}

fn is_shutting_down() -> bool {
    SHUTTING_DOWN.load(Ordering::SeqCst)
}

pub fn track_temp_dir(path: PathBuf) -> bool {
    let mut dirs = TEMP_DIRS.lock().unwrap();
    if is_shutting_down() {
        false
    } else {
        dirs.insert(path);
        true
    }
}

pub fn untrack_temp_dir(path: &Path) {
    TEMP_DIRS.lock().unwrap().remove(path);
}

async fn wait_for_signal() -> (&'static str, i32) {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};

        let mut interrupt = signal(SignalKind::interrupt()).expect("failed to listen for SIGINT");
        let mut terminate = signal(SignalKind::terminate()).expect("failed to listen for SIGTERM");
        tokio::select! {
            _ = interrupt.recv() => ("SIGINT", 130),
            _ = terminate.recv() => ("SIGTERM", 143),
        }
    }

    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
        ("SIGINT", 130)
    }
}

fn begin_shutdown() {
    // Holding the lock keeps track_temp_dir from adding a folder after the
    // flag is set.
    let _guard = TEMP_DIRS.lock().unwrap();
    SHUTTING_DOWN.store(true, Ordering::SeqCst);
}

async fn stop_and_exit(exit_code: i32) -> ! {
    terminate_children().await;
    remove_temp_dirs().await;

    std::process::exit(exit_code);
}

async fn terminate_children() {
    #[cfg(unix)]
    {
        let mut signaled = HashSet::new();
        let deadline = tokio::time::Instant::now() + GRACEFUL_TIMEOUT;
        loop {
            let pids = active_children();
            if pids.is_empty() {
                break;
            }
            for pid in pids {
                if signaled.insert(pid) {
                    signal_process(pid, libc::SIGTERM);
                }
            }
            if tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        for pid in active_children() {
            signal_process(pid, libc::SIGKILL);
        }
    }
}

fn active_children() -> Vec<u32> {
    ACTIVE_CHILDREN.lock().unwrap().iter().copied().collect()
}

#[cfg(unix)]
fn signal_process(pid: u32, signal: i32) {
    let pid = pid as i32;
    // Every child starts its own process group so the whole tree gets the signal.
    if unsafe { libc::kill(-pid, signal) } != 0 {
        unsafe { libc::kill(pid, signal) };
    }
}

async fn remove_temp_dirs() {
    let dirs: Vec<PathBuf> = TEMP_DIRS.lock().unwrap().drain().collect();
    for dir in dirs {
        let _ = tokio::fs::remove_dir_all(dir).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::Mutex as AsyncMutex;

    static TEST_LOCK: AsyncMutex<()> = AsyncMutex::const_new(());

    #[cfg(unix)]
    #[tokio::test]
    async fn sends_sigterm_to_tracked_process_groups() {
        let _guard = TEST_LOCK.lock().await;
        let mut command = Command::new("sleep");
        command.arg("30");
        let mut child = TrackedChild::spawn(command).unwrap();
        let pid = child.id().expect("child should have a pid");
        assert!(active_children().contains(&pid));

        signal_process(pid, libc::SIGTERM);
        let status = tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .expect("child ignored SIGTERM")
            .unwrap();
        assert!(!status.success());
        assert!(!active_children().contains(&pid));
        drop(child);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn wait_with_output_unregisters_child() {
        let _guard = TEST_LOCK.lock().await;
        let child = TrackedChild::spawn(Command::new("true")).unwrap();
        let pid = child.id().expect("child should have a pid");
        assert!(active_children().contains(&pid));
        let output = child.wait_with_output().await.unwrap();
        assert!(output.status.success());
        // Other tests can have their own tracked children running concurrently.
        assert!(!active_children().contains(&pid));
    }

    /// A panicking task must end the program even while other tasks wait on
    /// it forever. The panic hook is process-wide, so this runs in a child
    /// copy of the test binary.
    #[cfg(unix)]
    #[tokio::test]
    async fn panic_or_sigterm_stops_the_program() {
        const CHILD: &str = "SAV1N_SHUTDOWN_CHILD";
        const MODE: &str = "SAV1N_SHUTDOWN_MODE";
        if let Some(dir) = std::env::var_os(CHILD) {
            run(async move {
                assert!(track_temp_dir(PathBuf::from(dir)));
                match std::env::var(MODE).unwrap().as_str() {
                    "pipeline" => panic!("simulated pipeline failure"),
                    "task" => {
                        tokio::spawn(async { panic!("simulated task failure") });
                    }
                    "signal" => assert_eq!(unsafe { libc::raise(libc::SIGTERM) }, 0),
                    _ => unreachable!(),
                }
                // Like a pipeline stage waiting on the task that just failed.
                std::future::pending().await
            })
            .await;
            return;
        }

        for (mode, status, message) in [
            ("pipeline", 1, "simulated pipeline failure"),
            ("task", 1, "simulated task failure"),
            ("signal", 143, "Received SIGTERM"),
        ] {
            assert_shutdown(CHILD, MODE, mode, status, message).await;
        }
    }

    #[cfg(unix)]
    async fn assert_shutdown(
        child_env: &str,
        mode_env: &str,
        mode: &str,
        status: i32,
        message: &str,
    ) {
        let dir = std::env::temp_dir().join(format!("sav1n-exit-{}-{mode}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "shutdown::tests::panic_or_sigterm_stops_the_program",
                "--exact",
                "--nocapture",
            ])
            .env(child_env, &dir)
            .env(mode_env, mode)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        let output = tokio::time::timeout(Duration::from_secs(30), command.output()).await;
        let exists = dir.exists();
        let _ = std::fs::remove_dir_all(&dir);
        let output = output.expect("shutdown left the program running").unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(status), "{stderr}");
        assert!(stderr.contains(message), "{stderr}");
        assert!(!exists, "temporary folder was not removed");
    }

    #[tokio::test]
    async fn tracks_and_untracks_temp_dirs() {
        let dir = std::env::temp_dir().join(format!("sav1n-shutdown-{}", std::process::id()));
        track_temp_dir(dir.clone());
        assert!(TEMP_DIRS.lock().unwrap().contains(&dir));
        untrack_temp_dir(&dir);
        assert!(!TEMP_DIRS.lock().unwrap().contains(&dir));
    }
}
