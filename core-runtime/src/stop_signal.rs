//! Console shutdown signals for GG-CORE's standalone daemon (#219).
//!
//! Windows group-scoped graceful shutdown uses CTRL_BREAK_EVENT; unlike
//! CTRL_C_EVENT it can be targeted to a process group via Win32
//! GenerateConsoleCtrlEvent. Keep interactive Ctrl+C working unchanged.
//! Unix waits for SIGTERM as well as SIGINT.
//! This is not a substitute for native active-inference drain acceptance.

#[cfg(windows)]
pub(crate) async fn wait() -> std::io::Result<()> {
    // Register both handlers before waiting. Tokio treats Ctrl+C and
    // Ctrl+Break as distinct console events on Windows.
    let mut ctrl_c = tokio::signal::windows::ctrl_c()?;
    let mut ctrl_break = tokio::signal::windows::ctrl_break()?;
    tokio::select! {
        result = ctrl_c.recv() => received(result, "Ctrl+C"),
        result = ctrl_break.recv() => received(result, "Ctrl+Break"),
    }
}

#[cfg(windows)]
fn received(event: Option<()>, name: &str) -> std::io::Result<()> {
    event.ok_or_else(|| std::io::Error::other(format!("{name} signal listener closed")))
}

/// Unix supervisors (kubelet, systemd, `docker stop`) request a graceful stop with
/// SIGTERM; an interactive terminal sends SIGINT. Both start the same drain (#164).
#[cfg(unix)]
pub(crate) async fn wait() -> std::io::Result<()> {
    let (mut interrupt, mut terminate) = listeners()?;
    first(&mut interrupt, &mut terminate).await
}

#[cfg(unix)]
type Listener = tokio::signal::unix::Signal;

/// Registers both handlers before either is awaited, so neither signal can
/// take its default action once the daemon is serving.
#[cfg(unix)]
fn listeners() -> std::io::Result<(Listener, Listener)> {
    use tokio::signal::unix::{signal, SignalKind};
    Ok((
        signal(SignalKind::interrupt())?,
        signal(SignalKind::terminate())?,
    ))
}

#[cfg(unix)]
async fn first(interrupt: &mut Listener, terminate: &mut Listener) -> std::io::Result<()> {
    tokio::select! {
        result = interrupt.recv() => closed(result, "SIGINT"),
        result = terminate.recv() => closed(result, "SIGTERM"),
    }
}

#[cfg(unix)]
fn closed(event: Option<()>, name: &str) -> std::io::Result<()> {
    event.ok_or_else(|| std::io::Error::other(format!("{name} signal listener closed")))
}

#[cfg(not(any(windows, unix)))]
pub(crate) async fn wait() -> std::io::Result<()> {
    tokio::signal::ctrl_c().await
}

#[cfg(all(test, unix))]
mod unix_tests {
    use super::*;
    use std::time::Duration;

    async fn stops_on(signal: libc::c_int) {
        let (mut interrupt, mut terminate) = listeners().expect("register handlers");
        // SAFETY: both handlers are registered above, so raising the signal in
        // this process is delivered to them instead of taking the default action.
        assert_eq!(unsafe { libc::raise(signal) }, 0);
        let stop = first(&mut interrupt, &mut terminate);
        let result = tokio::time::timeout(Duration::from_secs(5), stop).await;
        assert!(
            matches!(result, Ok(Ok(()))),
            "signal {signal} did not request a stop"
        );
    }

    // One test: signals are process-wide, so parallel tests would wake each other.
    #[tokio::test]
    async fn sigterm_and_sigint_each_request_a_graceful_stop() {
        stops_on(libc::SIGTERM).await;
        stops_on(libc::SIGINT).await;
    }

    #[test]
    fn closed_listener_is_not_a_graceful_stop() {
        assert!(closed(None, "SIGTERM").is_err());
        assert!(closed(Some(()), "SIGTERM").is_ok());
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn missing_console_event_is_not_graceful_shutdown_success() {
        assert!(received(None, "Ctrl+Break").is_err());
        assert!(received(Some(()), "Ctrl+Break").is_ok());
        assert!(received(Some(()), "Ctrl+C").is_ok());
    }
}
