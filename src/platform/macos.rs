use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::command::{ensure_success, run_output, utf8_stdout};
use crate::config::{Config, Paths, write_derived};
use crate::error::{Error, Result};
use crate::platform::Platform;

const LABEL: &str = "com.zhimingcool.envup";
const CUSTOM_LABEL: &str = "com.zhimingcool.envup.custom";

struct Agent {
    label: &'static str,
    path: PathBuf,
    config: String,
}

impl Agent {
    fn for_store(paths: &Paths) -> Result<Self> {
        let base = paths.launch_agent_file();
        let root = std::path::absolute(paths.root())
            .map_err(|_| Error::Message("cannot resolve config directory".into()))?;
        let regular = directories::BaseDirs::new()
            .is_some_and(|dirs| root == dirs.home_dir().join(".config/envup"));
        let label = if regular { LABEL } else { CUSTOM_LABEL };
        let path = base.with_file_name(format!("{label}.plist"));
        let config = root
            .to_str()
            .filter(|s| !s.chars().any(char::is_control))
            .ok_or_else(|| Error::Message("invalid LaunchAgent config directory".into()))?
            .to_owned();
        Ok(Self {
            label,
            path,
            config,
        })
    }

    fn owns_plist(&self, contents: &str) -> bool {
        contents.contains(&format!("<string>{}</string>", self.label))
            && contents.contains("<key>ProgramArguments</key>")
            && contents.contains("<string>__restore</string>")
            && (self.label == LABEL || contents.contains(&self.config_entry()))
    }

    fn config_entry(&self) -> String {
        format!(
            "<key>ENVUP_CONFIG_DIR</key>\n<string>{}</string>",
            xml_escape(&self.config)
        )
    }

    fn validate_file(&self) -> Result<()> {
        if read_optional(&self.path)?.is_some_and(|text| !self.owns_plist(&text)) {
            return Err(Error::Message(format!(
                "refusing to change unmanaged LaunchAgent or a different config directory: {}",
                self.path.display()
            )));
        }
        Ok(())
    }

    fn owns_service(&self, output: &str) -> bool {
        loaded_service_is_managed(output)
            && (self.label == LABEL
                || output
                    .lines()
                    .any(|line| line.trim() == format!("ENVUP_CONFIG_DIR => {}", self.config)))
    }
}

const DOMAIN_ENVIRONMENT_KEY: &str = "ENVUP_PREFLIGHT";

pub struct MacOS;

struct UninstallPlan {
    path: PathBuf,
    service: String,
    loaded: bool,
    remove_plist: bool,
}

impl Platform for MacOS {
    fn name(&self) -> &'static str {
        "launchd"
    }

    fn preflight(&self, paths: &Paths) -> Result<()> {
        Agent::for_store(paths)?.validate_file()?;
        let output = run_output(
            "launchctl",
            ["getenv", DOMAIN_ENVIRONMENT_KEY],
            "check user domain",
        )?;
        ensure_success(&output, "launchctl", "check user domain")
    }

    fn get(&self, key: &str) -> Result<Option<String>> {
        let output = run_output("launchctl", ["getenv", key], "read environment")?;
        ensure_success(&output, "launchctl", "read environment")?;
        let mut value = utf8_stdout(output, "launchctl", "read environment")?;
        if value.ends_with('\n') {
            value.truncate(value.len() - 1);
        }
        if !value.is_empty() {
            return Ok(Some(value));
        }
        if environment_key_is_present(key)? {
            Ok(Some(String::new()))
        } else {
            Ok(None)
        }
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        let args = vec![
            OsString::from("setenv"),
            OsString::from(key),
            OsString::from(value),
        ];
        let output = run_output("launchctl", args, "set environment")?;
        ensure_success(&output, "launchctl", "set environment")
    }

    fn share(&self, key: &str, value: &str) -> Result<()> {
        let output = run_output(
            "/bin/launchctl",
            ["setenv", key, value],
            "share environment",
        )?;
        ensure_success(&output, "launchctl", "share environment")
    }

    fn unset(&self, key: &str) -> Result<()> {
        let output = run_output("launchctl", ["unsetenv", key], "unset environment")?;
        if output.status.success() || output.status.code() == Some(1) {
            Ok(())
        } else {
            ensure_success(&output, "launchctl", "unset environment")
        }
    }

    fn validate_uninstall(&self, paths: &Paths) -> Result<()> {
        uninstall_plan(paths).map(|_| ())
    }

    fn uninstall(&self, paths: &Paths) -> Result<()> {
        let plan = uninstall_plan(paths)?;
        if plan.loaded {
            let output = run_output(
                "launchctl",
                ["bootout", &plan.service],
                "unload LaunchAgent",
            )?;
            ensure_success(&output, "launchctl", "unload LaunchAgent")?;
        }
        if plan.remove_plist {
            std::fs::remove_file(&plan.path).map_err(|error| {
                Error::Message(format!(
                    "cannot remove LaunchAgent {}: {error}",
                    plan.path.display()
                ))
            })?;
        }
        Ok(())
    }

    fn install(
        &self,
        _config: &Config,
        paths: &Paths,
        executable: &Path,
        recovering: bool,
    ) -> Result<()> {
        let agent = Agent::for_store(paths)?;
        let label = agent.label;
        let expected = expected_plist(executable, &agent)?;
        let path = &agent.path;
        agent.validate_file()?;

        let uid = user_id()?;
        let service = format!("gui/{uid}/{label}");
        let status = run_output("launchctl", ["print", &service], "inspect LaunchAgent")?;
        let loaded = status.status.success();
        if loaded {
            let output = utf8_stdout(status, "launchctl", "inspect LaunchAgent")?;
            if !agent.owns_service(&output) {
                return Err(Error::Message(format!(
                    "LaunchAgent {label} is already loaded without a managed plist"
                )));
            }
        }

        let changed = write_derived(path, expected.as_bytes(), 0o644)?;
        if loaded && (changed || recovering) {
            let output = run_output("launchctl", ["bootout", &service], "unload LaunchAgent")?;
            ensure_success(&output, "launchctl", "unload LaunchAgent")?;
        }
        if !loaded || changed || recovering {
            let domain = format!("gui/{uid}");
            let path = path.to_string_lossy().into_owned();
            let output = run_output(
                "launchctl",
                ["bootstrap", &domain, &path],
                "load LaunchAgent",
            )?;
            ensure_success(&output, "launchctl", "load LaunchAgent")?;
        }
        Ok(())
    }

    fn integration_status(
        &self,
        _config: &Config,
        paths: &Paths,
        executable: &Path,
    ) -> Result<Option<String>> {
        let agent = Agent::for_store(paths)?;
        let label = agent.label;
        let expected = expected_plist(executable, &agent)?;
        match read_optional(&agent.path)? {
            Some(contents) if !agent.owns_plist(&contents) => {
                return Ok(Some("LaunchAgent is not managed by envup".to_owned()));
            }
            Some(contents) if contents != expected => {
                return Ok(Some(
                    "LaunchAgent content differs from the installed envup".to_owned(),
                ));
            }
            Some(_) => {}
            None => return Ok(Some("LaunchAgent is missing".to_owned())),
        }

        let uid = user_id()?;
        let service = format!("gui/{uid}/{label}");
        let output = run_output("launchctl", ["print", &service], "inspect LaunchAgent")?;
        if output.status.success() {
            let text = utf8_stdout(output, "launchctl", "inspect LaunchAgent")?;
            Ok((!agent.owns_service(&text))
                .then(|| "LaunchAgent belongs to a different configuration or executable".into()))
        } else {
            Ok(Some("LaunchAgent is not loaded".to_owned()))
        }
    }
}

fn uninstall_plan(paths: &Paths) -> Result<UninstallPlan> {
    let agent = Agent::for_store(paths)?;
    let label = agent.label;
    agent.validate_file()?;
    let remove_plist = agent
        .path
        .try_exists()
        .map_err(|_| Error::Message("cannot inspect LaunchAgent".into()))?;
    let uid = user_id()?;
    let service = format!("gui/{uid}/{label}");
    let status = run_output("launchctl", ["print", &service], "inspect LaunchAgent")?;
    let loaded = status.status.success();
    if !loaded && !matches!(status.status.code(), Some(1 | 113)) {
        return Err(Error::Message(format!(
            "cannot inspect LaunchAgent {label}: exit status {:?}",
            status.status.code()
        )));
    }
    if loaded {
        let output = utf8_stdout(status, "launchctl", "inspect LaunchAgent")?;
        if !agent.owns_service(&output) {
            return Err(Error::Message(format!(
                "refusing to unload unmanaged LaunchAgent {label}"
            )));
        }
    }
    Ok(UninstallPlan {
        path: agent.path,
        service,
        loaded,
        remove_plist,
    })
}

fn expected_plist(executable: &Path, agent: &Agent) -> Result<String> {
    let label = agent.label;
    let config = agent.config_entry();
    let executable = executable.to_str().ok_or_else(|| {
        Error::Message("the envup executable path must be valid UTF-8".to_owned())
    })?;
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n<key>Label</key>\n<string>{label}</string>\n<key>ProgramArguments</key>\n<array>\n<string>{}</string>\n<string>__restore</string>\n</array>\n<key>EnvironmentVariables</key>\n<dict>\n{config}\n</dict>\n<key>RunAtLoad</key>\n<true/>\n<key>LimitLoadToSessionType</key>\n<string>Aqua</string>\n</dict>\n</plist>\n",
        xml_escape(executable)
    ))
}

fn loaded_service_is_managed(contents: &str) -> bool {
    let mut arguments = false;
    let mut restore = false;
    for line in contents.lines() {
        let line = line.trim();
        if !arguments {
            if line == "arguments = {" {
                arguments = true;
            }
            continue;
        }
        if line == "}" {
            return restore;
        }
        if line == "__restore" {
            restore = true;
        }
    }
    false
}

fn read_optional(path: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(contents) => Ok(Some(contents)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::Message(format!(
            "cannot inspect LaunchAgent {}: {error}",
            path.display()
        ))),
    }
}

fn user_id() -> Result<String> {
    let output = run_output("id", ["-u"], "read user id")?;
    ensure_success(&output, "id", "read user id")?;
    let uid = utf8_stdout(output, "id", "read user id")?;
    Ok(uid.trim().to_owned())
}

fn environment_key_is_present(key: &str) -> Result<bool> {
    let uid = user_id()?;
    let domain = format!("gui/{uid}");
    let output = run_output("launchctl", ["print", &domain], "inspect environment")?;
    ensure_success(&output, "launchctl", "inspect environment")?;
    let output = utf8_stdout(output, "launchctl", "inspect environment")?;
    parse_environment_key_presence(&output, key)
}

fn parse_environment_key_presence(output: &str, key: &str) -> Result<bool> {
    let mut inside = false;
    let mut closed = false;
    for line in output.lines() {
        let line = line.trim();
        if !inside && line == "environment = {" {
            inside = true;
            continue;
        }
        if !inside {
            continue;
        }
        if line == "}" {
            closed = true;
            break;
        }
        if line.split_whitespace().next() == Some(key) {
            return Ok(true);
        }
    }
    if !inside {
        Err(Error::Message(
            "launchctl output has no domain environment block".to_owned(),
        ))
    } else if !closed {
        Err(Error::Message(
            "launchctl output has an incomplete domain environment block".to_owned(),
        ))
    } else {
        Ok(false)
    }
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_escaping_handles_executable_paths() {
        assert_eq!(xml_escape("a&b<c>'\""), "a&amp;b&lt;c&gt;&apos;&quot;");
    }

    #[test]
    fn domain_environment_distinguishes_missing_and_empty_keys() {
        let output =
            "gui/501 = {\n\tenvironment = {\n\t\tEMPTY = \"\"\n\t\tOTHER = \"example\"\n\t}\n}\n";
        assert!(parse_environment_key_presence(output, "EMPTY").unwrap());
        assert!(!parse_environment_key_presence(output, "MISSING").unwrap());
    }

    #[test]
    fn malformed_domain_environment_is_not_assumed_missing() {
        assert!(parse_environment_key_presence("gui/501 = {}\n", "KEY").is_err());
        assert!(
            parse_environment_key_presence("environment = {\n\tKEY = \"value\"\n", "OTHER")
                .is_err()
        );
    }

    #[test]
    fn loaded_service_requires_restore_in_program_arguments() {
        assert!(loaded_service_is_managed(
            "gui/501/com.zhimingcool.envup = {\n\targuments = {\n\t\t/usr/local/bin/envup\n\t\t__restore\n\t}\n}\n"
        ));
        assert!(!loaded_service_is_managed(
            "gui/501/com.zhimingcool.envup = {\n\targuments = {\n\t\t/bin/other\n\t}\n}\n"
        ));
        assert!(!loaded_service_is_managed(
            "environment = {\n\t\t__restore\n\t}\n"
        ));
        assert!(!loaded_service_is_managed("arguments = {\n\t\t__restore\n"));
    }

    #[test]
    fn managed_plist_requires_envup_restore_entrypoint() {
        let agent = Agent::for_store(&Paths::from_root("/tmp/example")).unwrap();
        let plist = expected_plist(Path::new("/usr/local/bin/envup"), &agent).unwrap();
        assert!(agent.owns_plist(&plist));
        assert!(!agent.owns_plist("<plist><string>__restore</string></plist>"));
    }
}
