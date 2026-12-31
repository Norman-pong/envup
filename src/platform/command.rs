use std::ffi::OsStr;
use std::io::Read;
use std::process::{Command, ExitStatus, Stdio};
use std::time::Duration;

use wait_timeout::ChildExt;

use crate::error::{Error, Result};

pub(super) struct CommandOutput {
    pub(super) status: ExitStatus,
    pub(super) stdout: Vec<u8>,
}

pub(super) fn run_output<I, S>(program: &str, args: I, action: &str) -> Result<CommandOutput>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run_command(Command::new(program).args(args), program, action)
}

pub(super) fn run_command(
    command: &mut Command,
    program: &str,
    action: &str,
) -> Result<CommandOutput> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| Error::Message(format!("cannot start {program} for {action}: {error}")))?;

    let stdout = child.stdout.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            pipe.read_to_end(&mut bytes).map(|_| bytes)
        })
    });
    let stderr = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            pipe.read_to_end(&mut bytes).map(|_| bytes)
        })
    });

    let status = child
        .wait_timeout(Duration::from_secs(10))
        .map_err(|error| Error::Message(format!("cannot wait for {program} {action}: {error}")))?;
    let Some(status) = status else {
        let _ = child.kill();
        let _ = child.wait();
        join_reader(stdout, program, action)?;
        join_reader(stderr, program, action)?;
        return Err(Error::Message(format!(
            "{program} {action} timed out after 10 seconds"
        )));
    };

    let stdout = join_reader(stdout, program, action)?.unwrap_or_default();
    let _ = join_reader(stderr, program, action)?;
    Ok(CommandOutput { status, stdout })
}

fn join_reader(
    reader: Option<std::thread::JoinHandle<std::io::Result<Vec<u8>>>>,
    program: &str,
    action: &str,
) -> Result<Option<Vec<u8>>> {
    reader
        .map(|reader| {
            reader
                .join()
                .map_err(|_| Error::Message(format!("cannot read {program} {action} output")))?
                .map_err(|error| {
                    Error::Message(format!("cannot read {program} {action} output: {error}"))
                })
        })
        .transpose()
}

pub(super) fn ensure_success(output: &CommandOutput, program: &str, action: &str) -> Result<()> {
    if output.status.success() {
        Ok(())
    } else {
        Err(Error::Message(format!(
            "{program} {action} failed with {}",
            output.status
        )))
    }
}

pub(super) fn utf8_stdout(output: CommandOutput, program: &str, action: &str) -> Result<String> {
    String::from_utf8(output.stdout)
        .map_err(|_| Error::Message(format!("{program} {action} returned non-UTF-8 output")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_large_output_without_pipe_deadlock() {
        let script = "i=0; while [ $i -lt 20000 ]; do printf 0123456789; i=$((i + 1)); done";
        let output = run_output("sh", ["-c", script], "test output").unwrap();
        assert_eq!(output.stdout.len(), 200_000);
    }

    #[test]
    fn failures_do_not_echo_command_arguments() {
        let script = "exit 7";
        let output = run_output("sh", ["-c", script], "secret operation").unwrap();
        let error = ensure_success(&output, "sh", "secret operation")
            .unwrap_err()
            .to_string();
        assert!(error.contains("secret operation"));
        assert!(!error.contains(script));
    }
}
