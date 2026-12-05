use std::{
    error::Error,
    fmt, io,
    net::Ipv4Addr,
    path::Path,
    process::{ExitStatus, Stdio},
    time::Duration,
};

use rustix::{
    io::Errno,
    process::{Pid, Signal, kill_process},
};
use tokio::{
    process::{Child, Command},
    time::{Instant, sleep, timeout},
};

use crate::{BaresipControl, TransportError};

#[derive(Debug)]
pub enum ProcessError {
    Io(io::Error),
    Exited(ExitStatus),
    StartupTimeout,
    Control(TransportError),
}

impl fmt::Display for ProcessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "baresip process error: {error}"),
            Self::Exited(status) => write!(f, "baresip exited during startup: {status}"),
            Self::StartupTimeout => f.write_str("baresip control interface did not become ready"),
            Self::Control(error) => error.fmt(f),
        }
    }
}

impl Error for ProcessError {}

impl From<io::Error> for ProcessError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Owns one baresip child, not its bus or configuration directory.
pub struct BaresipProcess {
    child: Child,
}

impl BaresipProcess {
    /// The caller owns the private bus, trusted configuration, and fresh session ID.
    /// Readiness verifies the control interface, not provider registration.
    pub async fn start(
        config_dir: &Path,
        private_address: &str,
        bind_ip: Ipv4Addr,
        session_id: String,
        startup_timeout: Duration,
        command_timeout: Duration,
    ) -> Result<(Self, BaresipControl), ProcessError> {
        BaresipControl::validate_address(private_address).map_err(ProcessError::Control)?;
        let mut child = Command::new("baresip")
            .args(["-4", "-n", &bind_ip.to_string(), "-c", "-f"])
            .arg(config_dir)
            .env("DBUS_SESSION_BUS_ADDRESS", private_address)
            .env_remove("DBUS_SYSTEM_BUS_ADDRESS")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let pid = child.id().expect("newly started child has a PID");
        let deadline = Instant::now() + startup_timeout;
        loop {
            if let Some(status) = child.try_wait()? {
                return Err(ProcessError::Exited(status));
            }
            if Instant::now() >= deadline {
                child.kill().await?;
                return Err(ProcessError::StartupTimeout);
            }
            let attempt = async {
                let control = BaresipControl::connect(
                    private_address,
                    pid,
                    session_id.clone(),
                    command_timeout,
                )
                .await?;
                control.invoke("reginfo").await?;
                Ok(control)
            };
            match timeout(
                (deadline - Instant::now()).min(Duration::from_millis(500)),
                attempt,
            )
            .await
            {
                Ok(Ok(control)) => return Ok((Self { child }, control)),
                Ok(Err(
                    error @ (TransportError::UnexpectedOwner | TransportError::InvalidAddress),
                )) => {
                    child.kill().await?;
                    return Err(ProcessError::Control(error));
                }
                _ => sleep(Duration::from_millis(25)).await,
            }
        }
    }

    /// Wait for child exit; can be selected alongside control events.
    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        self.child.wait().await
    }

    /// Request graceful shutdown and escalate to a kill if the grace period expires.
    pub async fn shutdown(mut self, grace: Duration) -> io::Result<ExitStatus> {
        if let Some(status) = self.child.try_wait()? {
            return Ok(status);
        }
        let pid = self
            .child
            .id()
            .and_then(|pid| i32::try_from(pid).ok())
            .and_then(Pid::from_raw)
            .ok_or_else(|| io::Error::other("invalid baresip process ID"))?;
        match kill_process(pid, Signal::TERM) {
            Ok(()) | Err(Errno::SRCH) => {}
            Err(error) => return Err(error.into()),
        }
        if let Ok(status) = timeout(grace, self.wait()).await {
            return status;
        }
        self.child.kill().await?;
        self.wait().await
    }
}
