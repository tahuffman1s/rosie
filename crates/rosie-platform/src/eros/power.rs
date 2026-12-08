//! Power off and restart: a configured command, else the reboot syscall.
use std::io;
use std::process::Command;

pub struct ErosPower {
    poweroff: Option<String>,
    reboot: Option<String>,
}

impl ErosPower {
    /// EROS_POWEROFF_CMD / EROS_REBOOT_CMD; empty means the syscall.
    pub fn from_env() -> Self {
        let get = |name: &str| Some(crate::eros::env_or(name, "")).filter(|s| !s.trim().is_empty());
        Self::with_commands(get("EROS_POWEROFF_CMD"), get("EROS_REBOOT_CMD"))
    }

    pub fn with_commands(poweroff: Option<String>, reboot: Option<String>) -> Self {
        ErosPower { poweroff, reboot }
    }
}

fn run(cmd: &str) -> io::Result<()> {
    let status = Command::new("sh").arg("-c").arg(cmd).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("`{cmd}` failed: {status}")))
    }
}

fn syscall(op: libc::c_int) -> io::Result<()> {
    // SAFETY: plain syscalls; on success reboot() does not return.
    unsafe {
        libc::sync();
        if libc::reboot(op) != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

impl crate::Power for ErosPower {
    fn power_off(&mut self) -> io::Result<()> {
        match &self.poweroff {
            Some(c) => run(c),
            None => syscall(libc::LINUX_REBOOT_CMD_POWER_OFF),
        }
    }

    fn reboot(&mut self) -> io::Result<()> {
        match &self.reboot {
            Some(c) => run(c),
            None => syscall(libc::LINUX_REBOOT_CMD_RESTART),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Power;

    #[test]
    fn commands_run() {
        let dir = std::env::temp_dir();
        let a = dir.join(format!("rosie-power-off-{}", std::process::id()));
        let b = dir.join(format!("rosie-power-rb-{}", std::process::id()));
        let mut p = ErosPower::with_commands(
            Some(format!("touch {}", a.display())),
            Some(format!("touch {}", b.display())),
        );
        p.power_off().unwrap();
        assert!(a.exists() && !b.exists());
        p.reboot().unwrap();
        assert!(b.exists());
        let _ = std::fs::remove_file(a);
        let _ = std::fs::remove_file(b);
    }

    #[test]
    fn failing_command_errors() {
        let mut p = ErosPower::with_commands(Some("exit 3".into()), Some("false".into()));
        assert!(p.power_off().is_err());
        assert!(p.reboot().is_err());
    }
}
