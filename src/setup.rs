use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use directories::BaseDirs;

use crate::config::write_derived;
use crate::error::{Error, Result, io};
use crate::shell::ShellKind;

const BEGIN_MARKER: &str = "# >>> envup initialize >>>";
const END_MARKER: &str = "# <<< envup initialize <<<";
const FISH_INTEGRATION: &str = "if command -sq envup\n    envup init fish | source\nend\n";

#[derive(Debug, Clone)]
pub(crate) struct Context {
    pub home: PathBuf,
    pub shell: Option<OsString>,
    pub xdg_config_home: Option<PathBuf>,
    pub zdotdir: Option<PathBuf>,
    #[cfg(windows)]
    pub powershell_module_path: Option<OsString>,
    pub path: Option<OsString>,
}

impl Context {
    pub fn discover() -> Result<Self> {
        let home = home_dir()
            .ok_or_else(|| Error::Message("cannot determine the user home directory".to_owned()))?;
        Ok(Self {
            home,
            shell: std::env::var_os("SHELL"),
            xdg_config_home: std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute()),
            zdotdir: std::env::var_os("ZDOTDIR").map(PathBuf::from),
            #[cfg(windows)]
            powershell_module_path: std::env::var_os("PSModulePath"),
            path: std::env::var_os("PATH"),
        })
    }

    #[cfg(test)]
    pub fn at(home: impl Into<PathBuf>) -> Self {
        Self {
            home: home.into(),
            shell: None,
            xdg_config_home: None,
            zdotdir: None,
            #[cfg(windows)]
            powershell_module_path: None,
            path: None,
        }
    }

    pub fn shell_kind(&self, requested: Option<ShellKind>) -> Result<ShellKind> {
        if let Some(kind) = requested {
            return Ok(kind);
        }
        if let Some(shell) = &self.shell {
            let shell = shell.to_str().ok_or_else(|| {
                Error::Message("SHELL must be valid UTF-8 or use --shell".to_owned())
            })?;
            let name = Path::new(shell)
                .file_name()
                .and_then(OsStr::to_str)
                .unwrap_or(shell);
            let name = name.strip_suffix(".exe").unwrap_or(name);
            return ShellKind::parse(name).ok_or_else(|| {
                Error::Message(format!(
                    "cannot detect a supported shell from SHELL={shell}; use --shell fish, bash, zsh, or powershell"
                ))
            });
        }
        if cfg!(windows) {
            return Ok(ShellKind::Powershell);
        }
        Err(Error::Message(
            "cannot detect the current shell; use --shell fish, bash, zsh, or powershell"
                .to_owned(),
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change {
    Create,
    Update,
    Unchanged,
}

#[derive(Debug)]
pub(crate) struct InstalledFile {
    pub path: PathBuf,
    pub change: Change,
}

#[derive(Debug)]
pub(crate) struct Installation {
    pub kind: ShellKind,
    pub files: Vec<InstalledFile>,
}

impl Installation {
    pub fn preview(&self) -> String {
        self.render(
            |change| match change {
                Change::Create => "Would create",
                Change::Update => "Would update",
                Change::Unchanged => "Already installed",
            },
            false,
        )
    }

    pub fn completed(&self) -> String {
        self.render(
            |change| match change {
                Change::Create => "installed",
                Change::Update => "updated",
                Change::Unchanged => "already installed",
            },
            true,
        )
    }

    pub fn summary(&self) -> String {
        let paths = self
            .files
            .iter()
            .map(|file| file.path.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        format!("{} integration: {paths}", self.kind.name())
    }

    fn render(&self, action: impl Fn(Change) -> &'static str, check: bool) -> String {
        let mut output = String::new();
        for file in &self.files {
            output.push_str(&format!(
                "{}{} {} integration: {}\n",
                if check { "✓ " } else { "" },
                action(file.change),
                self.kind.name(),
                file.path.display()
            ));
        }
        output
    }
}

pub(crate) fn install_shell(
    context: &Context,
    kind: ShellKind,
    dry_run: bool,
) -> Result<Installation> {
    let mut plans = Vec::new();
    for path in target_paths(context, kind) {
        let existing = read_optional(&path)?;
        if kind == ShellKind::Fish && existing.is_none() {
            let startup = config_home(context).join("fish").join("config.fish");
            if let Some(contents) = read_optional(&startup)?
                && fish_integration_present(&contents)
            {
                return Ok(Installation {
                    kind,
                    files: vec![InstalledFile {
                        path: startup,
                        change: Change::Unchanged,
                    }],
                });
            }
        }
        let (contents, change) = plan_file(kind, &path, existing)?;
        plans.push((path, contents, change));
    }

    let mut written = Vec::new();
    if !dry_run {
        for (path, contents, change) in &plans {
            if *change == Change::Unchanged {
                continue;
            }
            if let Err(error) = write_preserving_symlink(path, contents.as_bytes()) {
                if written.is_empty() {
                    return Err(error);
                }
                let completed = written
                    .iter()
                    .map(|path: &PathBuf| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(Error::Message(format!(
                    "shell setup is incomplete; updated {completed}; {error}. Run `envup setup` to finish installation"
                )));
            }
            written.push(path.clone());
        }
    }
    Ok(Installation {
        kind,
        files: plans
            .into_iter()
            .map(|(path, _, change)| InstalledFile { path, change })
            .collect(),
    })
}

fn plan_file(kind: ShellKind, path: &Path, existing: Option<String>) -> Result<(String, Change)> {
    match (kind, existing) {
        (ShellKind::Fish, None) => Ok((FISH_INTEGRATION.to_owned(), Change::Create)),
        (ShellKind::Fish, Some(existing)) if existing.trim().is_empty() => {
            Ok((FISH_INTEGRATION.to_owned(), Change::Update))
        }
        (ShellKind::Fish, Some(existing)) if fish_integration_present(&existing) => {
            Ok((existing, Change::Unchanged))
        }
        (ShellKind::Fish, Some(_)) => Err(Error::Message(format!(
            "refusing to overwrite unrecognized Fish integration {}",
            path.display()
        ))),
        (_, None) => Ok((managed_block(kind), Change::Create)),
        (_, Some(existing)) => merge_managed_block(kind, existing, path),
    }
}

#[derive(Debug)]
pub(crate) struct ShellUninstall {
    pub files: Vec<InstalledFile>,
}

impl ShellUninstall {
    pub fn preview(&self) -> String {
        self.render(false)
    }

    pub fn completed(&self) -> String {
        self.render(true)
    }

    fn render(&self, completed: bool) -> String {
        let mut output = String::new();
        for file in &self.files {
            let action = match (completed, file.change) {
                (_, Change::Unchanged) => "no envup integration present at",
                (true, _) => "removed envup integration from",
                (false, _) => "Would remove envup integration from",
            };
            output.push_str(&format!(
                "{}{} {}\n",
                if completed { "✓ " } else { "" },
                action,
                file.path.display()
            ));
        }
        output
    }
}

enum RemovalAction {
    Rewrite(String),
    Delete,
    Unchanged,
}

pub(crate) fn uninstall_shell(
    context: &Context,
    kind: ShellKind,
    dry_run: bool,
) -> Result<ShellUninstall> {
    let fish_primary = config_home(context)
        .join("fish")
        .join("conf.d")
        .join("envup.fish");
    let mut paths = removal_target_paths(context, kind);
    if kind == ShellKind::Fish {
        paths.push(config_home(context).join("fish").join("config.fish"));
    }

    let mut plans = Vec::new();
    for path in paths {
        let existing = read_optional(&path)?;
        let action = match existing {
            Some(existing) => plan_removal(kind, &path, existing, path == fish_primary)?,
            None => RemovalAction::Unchanged,
        };
        plans.push((path, action));
    }

    let mut written = Vec::new();
    if !dry_run {
        for (path, action) in &plans {
            let result = match action {
                RemovalAction::Rewrite(contents) => {
                    write_preserving_symlink(path, contents.as_bytes())
                }
                RemovalAction::Delete => remove_integration_file(path),
                RemovalAction::Unchanged => continue,
            };
            if let Err(error) = result {
                if written.is_empty() {
                    return Err(error);
                }
                let completed = written
                    .iter()
                    .map(|path: &PathBuf| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(Error::Message(format!(
                    "shell uninstall is incomplete; updated {completed}; {error}. Run `envup uninstall` to finish removal"
                )));
            }
            written.push(path.clone());
        }
    }

    Ok(ShellUninstall {
        files: plans
            .into_iter()
            .map(|(path, action)| InstalledFile {
                path,
                change: match action {
                    RemovalAction::Unchanged => Change::Unchanged,
                    _ => Change::Update,
                },
            })
            .collect(),
    })
}

fn removal_target_paths(context: &Context, kind: ShellKind) -> Vec<PathBuf> {
    if kind == ShellKind::Bash {
        return [".bashrc", ".bash_profile", ".bash_login", ".profile"]
            .into_iter()
            .map(|name| context.home.join(name))
            .collect();
    }
    target_paths(context, kind)
}

fn plan_removal(
    kind: ShellKind,
    path: &Path,
    existing: String,
    fish_primary: bool,
) -> Result<RemovalAction> {
    if kind == ShellKind::Fish {
        let mut remaining = existing.clone();
        let block_count = remaining.matches(FISH_INTEGRATION).count();
        if block_count > 1 {
            return Err(Error::Message(format!(
                "refusing to remove an unrecognized Fish integration in {}",
                path.display()
            )));
        }
        if block_count == 1 {
            remaining = remaining.replacen(FISH_INTEGRATION, "", 1);
        }
        if fish_managed_integration_present(&remaining) {
            return Err(Error::Message(format!(
                "refusing to remove unrecognized Fish integration {}",
                path.display()
            )));
        }
        let (remaining, legacy_removed) = remove_legacy_lines(kind, &remaining);
        if block_count == 0 && !legacy_removed {
            if existing.contains("envup") && fish_primary {
                return Err(Error::Message(format!(
                    "refusing to remove unrecognized Fish integration {}",
                    path.display()
                )));
            }
            return Ok(RemovalAction::Unchanged);
        }
        if fish_primary && remaining.trim().is_empty() {
            return Ok(RemovalAction::Delete);
        }
        return Ok(RemovalAction::Rewrite(remaining));
    }

    let block = managed_block(kind);
    let marked = existing.contains(BEGIN_MARKER) || existing.contains(END_MARKER);
    let mut remaining = existing.clone();
    let mut removed = false;
    if marked {
        if existing.matches(BEGIN_MARKER).count() != 1
            || existing.matches(END_MARKER).count() != 1
            || existing.matches(&block).count() != 1
        {
            return Err(Error::Message(format!(
                "refusing to remove an unrecognized envup block in {}",
                path.display()
            )));
        }
        let start = remaining.find(&block).unwrap();
        let mut prefix = remaining[..start].to_owned();
        if prefix.ends_with("\n\n") {
            prefix.pop();
        }
        remaining = format!("{prefix}{}", &remaining[start + block.len()..]);
        removed = true;
    }
    let (remaining, legacy_removed) = remove_legacy_lines(kind, &remaining);
    if removed || legacy_removed {
        Ok(RemovalAction::Rewrite(remaining))
    } else {
        Ok(RemovalAction::Unchanged)
    }
}

fn remove_legacy_lines(kind: ShellKind, contents: &str) -> (String, bool) {
    let expected = match kind {
        ShellKind::Fish => "envup init fish | source",
        ShellKind::Bash => "eval \"$(envup init bash)\"",
        ShellKind::Zsh => "eval \"$(envup init zsh)\"",
        ShellKind::Powershell => "Invoke-Expression (envup init powershell | Out-String)",
    };
    let mut output = String::new();
    let mut removed = false;
    for segment in contents.split_inclusive('\n') {
        if segment.trim() == expected {
            removed = true;
        } else {
            output.push_str(segment);
        }
    }
    (output, removed)
}

pub(crate) fn executable_is_on_path(context: &Context, executable: &Path) -> bool {
    let Some(parent) = executable.parent() else {
        return false;
    };
    let Some(path) = &context.path else {
        return false;
    };
    std::env::split_paths(path).any(|entry| paths_equal(&entry, parent))
}

#[cfg(windows)]
fn paths_equal(left: &Path, right: &Path) -> bool {
    left.to_string_lossy()
        .eq_ignore_ascii_case(&right.to_string_lossy())
}

#[cfg(not(windows))]
fn paths_equal(left: &Path, right: &Path) -> bool {
    left == right
}

fn target_paths(context: &Context, kind: ShellKind) -> Vec<PathBuf> {
    match kind {
        ShellKind::Fish => vec![
            config_home(context)
                .join("fish")
                .join("conf.d")
                .join("envup.fish"),
        ],
        ShellKind::Bash => vec![
            context.home.join(".bashrc"),
            bash_login_startup(&context.home),
        ],
        ShellKind::Zsh => vec![
            context
                .zdotdir
                .as_ref()
                .map(|path| {
                    if path.is_absolute() {
                        path.clone()
                    } else {
                        context.home.join(path)
                    }
                })
                .unwrap_or_else(|| context.home.clone())
                .join(".zshrc"),
        ],
        ShellKind::Powershell => vec![powershell_profile(context)],
    }
}

fn bash_login_startup(home: &Path) -> PathBuf {
    for name in [".bash_profile", ".bash_login"] {
        let path = home.join(name);
        if path.exists() {
            return path;
        }
    }
    let profile = home.join(".profile");
    if profile.exists() {
        profile
    } else {
        home.join(".bash_profile")
    }
}

fn config_home(context: &Context) -> PathBuf {
    context
        .xdg_config_home
        .clone()
        .unwrap_or_else(|| context.home.join(".config"))
}

#[cfg(windows)]
fn powershell_profile(context: &Context) -> PathBuf {
    let uses_powershell = context
        .powershell_module_path
        .as_deref()
        .is_some_and(|value| has_documents_module(value, "PowerShell"));
    let directory = if uses_powershell {
        "PowerShell"
    } else {
        "WindowsPowerShell"
    };
    context
        .home
        .join("Documents")
        .join(directory)
        .join("Microsoft.PowerShell_profile.ps1")
}

#[cfg(windows)]
fn has_documents_module(module_path: &OsStr, edition: &str) -> bool {
    std::env::split_paths(module_path).any(|path| {
        let components: Vec<_> = path
            .components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect();
        components.windows(3).any(|parts| {
            parts[0].eq_ignore_ascii_case("Documents")
                && parts[1].eq_ignore_ascii_case(edition)
                && parts[2].eq_ignore_ascii_case("Modules")
        })
    })
}

#[cfg(not(windows))]
fn powershell_profile(context: &Context) -> PathBuf {
    context
        .home
        .join(".config")
        .join("powershell")
        .join("Microsoft.PowerShell_profile.ps1")
}

fn home_dir() -> Option<PathBuf> {
    let home = BaseDirs::new().map(|base| base.home_dir().to_path_buf());
    #[cfg(windows)]
    let home = home.or_else(|| {
        ["USERPROFILE", "HOME"].into_iter().find_map(|name| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        })
    });
    home
}

fn read_optional(path: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(contents) => Ok(Some(contents)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io("cannot read shell startup file", path, error)),
    }
}

fn fish_integration_present(contents: &str) -> bool {
    contents
        .lines()
        .any(|line| line.trim() == "envup init fish | source")
}

fn fish_managed_integration_present(contents: &str) -> bool {
    fish_integration_present(contents)
        && contents
            .lines()
            .any(|line| line.trim() == "if command -sq envup")
}

fn managed_block(kind: ShellKind) -> String {
    match kind {
        ShellKind::Fish => FISH_INTEGRATION.to_owned(),
        ShellKind::Bash | ShellKind::Zsh => format!(
            "{BEGIN_MARKER}\nif command -v envup >/dev/null 2>&1; then\n    eval \"$(envup init {})\"\nfi\n{END_MARKER}\n",
            kind.name()
        ),
        ShellKind::Powershell => format!(
            "{BEGIN_MARKER}\nif (Get-Command envup -CommandType Application -ErrorAction SilentlyContinue) {{\n    Invoke-Expression (envup init powershell | Out-String)\n}}\n{END_MARKER}\n"
        ),
    }
}

fn merge_managed_block(
    kind: ShellKind,
    mut existing: String,
    path: &Path,
) -> Result<(String, Change)> {
    let block = managed_block(kind);
    let marked = existing.contains(BEGIN_MARKER) || existing.contains(END_MARKER);
    if marked {
        if existing.matches(BEGIN_MARKER).count() == 1
            && existing.matches(END_MARKER).count() == 1
            && existing.matches(&block).count() == 1
        {
            return Ok((existing, Change::Unchanged));
        }
        return Err(Error::Message(format!(
            "refusing to modify an unrecognized envup block in {}",
            path.display()
        )));
    }
    if legacy_integration_present(kind, &existing) {
        return Ok((existing, Change::Unchanged));
    }
    if !existing.is_empty() {
        if !existing.ends_with('\n') {
            existing.push('\n');
        }
        existing.push('\n');
    }
    existing.push_str(&block);
    Ok((existing, Change::Update))
}

fn legacy_integration_present(kind: ShellKind, contents: &str) -> bool {
    let expected = match kind {
        ShellKind::Fish => "envup init fish | source",
        ShellKind::Bash => "eval \"$(envup init bash)\"",
        ShellKind::Zsh => "eval \"$(envup init zsh)\"",
        ShellKind::Powershell => "Invoke-Expression (envup init powershell | Out-String)",
    };
    contents.lines().any(|line| line.trim() == expected)
}

fn remove_integration_file(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => write_preserving_symlink(path, b""),
        Ok(_) => match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io("cannot remove shell integration", path, error)),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io("cannot inspect shell integration", path, error)),
    }
}

fn write_preserving_symlink(path: &Path, contents: &[u8]) -> Result<()> {
    let destination = match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => std::fs::canonicalize(path)
            .map_err(|error| io("cannot resolve shell startup symlink", path, error))?,
        Ok(_) => path.to_path_buf(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => path.to_path_buf(),
        Err(error) => return Err(io("cannot inspect shell startup file", path, error)),
    };
    write_derived(&destination, contents, 0o600).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn only_file(installation: &Installation) -> &InstalledFile {
        assert_eq!(installation.files.len(), 1);
        &installation.files[0]
    }

    #[test]
    fn detects_shell_from_executable_name() {
        let mut context = Context::at("/tmp/home");
        context.shell = Some(OsString::from("/opt/homebrew/bin/fish"));
        assert_eq!(context.shell_kind(None).unwrap(), ShellKind::Fish);
        assert_eq!(
            context.shell_kind(Some(ShellKind::Zsh)).unwrap(),
            ShellKind::Zsh
        );
    }

    #[test]
    fn fish_install_is_idempotent_and_dry_run_has_no_side_effects() {
        let directory = tempfile::tempdir().unwrap();
        let context = Context::at(directory.path());
        let path = directory.path().join(".config/fish/conf.d/envup.fish");

        let planned = install_shell(&context, ShellKind::Fish, true).unwrap();
        assert_eq!(only_file(&planned).change, Change::Create);
        assert!(!path.exists());

        assert_eq!(
            only_file(&install_shell(&context, ShellKind::Fish, false).unwrap()).change,
            Change::Create
        );
        let contents = std::fs::read_to_string(&path).unwrap();
        assert_eq!(contents, FISH_INTEGRATION);
        assert_eq!(
            only_file(&install_shell(&context, ShellKind::Fish, false).unwrap()).change,
            Change::Unchanged
        );
        assert_eq!(std::fs::read_to_string(path).unwrap(), contents);
    }

    #[test]
    fn custom_fish_and_zsh_config_roots_are_respected() {
        let directory = tempfile::tempdir().unwrap();
        let mut context = Context::at(directory.path());
        context.xdg_config_home = Some(directory.path().join("xdg"));
        context.zdotdir = Some(PathBuf::from("zsh-config"));

        assert_eq!(
            target_paths(&context, ShellKind::Fish),
            vec![directory.path().join("xdg/fish/conf.d/envup.fish")]
        );
        assert_eq!(
            target_paths(&context, ShellKind::Zsh),
            vec![directory.path().join("zsh-config/.zshrc")]
        );
    }

    #[test]
    fn powershell_setup_writes_the_profile_block() {
        let directory = tempfile::tempdir().unwrap();
        let context = Context::at(directory.path());
        let installation = install_shell(&context, ShellKind::Powershell, false).unwrap();
        let contents = std::fs::read_to_string(&only_file(&installation).path).unwrap();
        assert!(contents.contains("Get-Command envup -CommandType Application"));
        assert!(contents.contains("Invoke-Expression (envup init powershell | Out-String)"));
        assert_eq!(contents.matches(BEGIN_MARKER).count(), 1);
    }

    #[test]
    fn posix_setup_preserves_existing_startup_contents() {
        let directory = tempfile::tempdir().unwrap();
        let context = Context::at(directory.path());
        let path = directory.path().join(".bashrc");
        std::fs::write(&path, "export EXISTING=value").unwrap();

        let installation = install_shell(&context, ShellKind::Bash, false).unwrap();
        assert_eq!(installation.files.len(), 2);
        let installed = installation
            .files
            .iter()
            .find(|file| file.path == path)
            .unwrap();
        assert_eq!(installed.change, Change::Update);
        let contents = std::fs::read_to_string(&path).unwrap();
        assert!(contents.starts_with("export EXISTING=value\n\n"));
        assert_eq!(contents.matches(BEGIN_MARKER).count(), 1);
        assert_eq!(contents.matches(END_MARKER).count(), 1);
        assert!(contents.contains("eval \"$(envup init bash)\""));
        assert!(directory.path().join(".bash_profile").is_file());
    }

    #[test]
    fn bash_setup_reuses_an_existing_profile() {
        let directory = tempfile::tempdir().unwrap();
        let context = Context::at(directory.path());
        let profile = directory.path().join(".profile");
        std::fs::write(&profile, "export EXISTING=value\n").unwrap();

        let installation = install_shell(&context, ShellKind::Bash, false).unwrap();
        assert_eq!(installation.files[1].path, profile);
        assert!(!directory.path().join(".bash_profile").exists());
        assert!(
            std::fs::read_to_string(directory.path().join(".profile"))
                .unwrap()
                .contains("export EXISTING=value")
        );
    }

    #[test]
    fn bash_planning_errors_occur_before_any_file_is_written() {
        let directory = tempfile::tempdir().unwrap();
        let context = Context::at(directory.path());
        std::fs::create_dir(directory.path().join(".bash_profile")).unwrap();

        assert!(install_shell(&context, ShellKind::Bash, false).is_err());
        assert!(!directory.path().join(".bashrc").exists());
    }

    #[test]
    fn existing_fish_config_integration_is_reused() {
        let directory = tempfile::tempdir().unwrap();
        let context = Context::at(directory.path());
        let startup = directory.path().join(".config/fish/config.fish");
        std::fs::create_dir_all(startup.parent().unwrap()).unwrap();
        std::fs::write(&startup, "envup init fish | source\n").unwrap();

        let installation = install_shell(&context, ShellKind::Fish, false).unwrap();
        assert_eq!(only_file(&installation).change, Change::Unchanged);
        assert_eq!(only_file(&installation).path, startup);
        assert!(
            !directory
                .path()
                .join(".config/fish/conf.d/envup.fish")
                .exists()
        );
    }

    #[test]
    fn legacy_and_unrecognized_integrations_are_not_duplicated_or_overwritten() {
        let directory = tempfile::tempdir().unwrap();
        let context = Context::at(directory.path());
        let zsh = directory.path().join(".zshrc");
        std::fs::write(&zsh, "eval \"$(envup init zsh)\"\n").unwrap();
        assert_eq!(
            only_file(&install_shell(&context, ShellKind::Zsh, false).unwrap()).change,
            Change::Unchanged
        );

        let fish = directory.path().join(".config/fish/conf.d/envup.fish");
        std::fs::create_dir_all(fish.parent().unwrap()).unwrap();
        std::fs::write(&fish, "set -gx CUSTOM value\n").unwrap();
        assert!(install_shell(&context, ShellKind::Fish, false).is_err());
        assert_eq!(
            std::fs::read_to_string(fish).unwrap(),
            "set -gx CUSTOM value\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn updating_a_symlink_preserves_the_link() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().unwrap();
        let context = Context::at(directory.path());
        let target = directory.path().join("actual-zshrc");
        let link = directory.path().join(".zshrc");
        std::fs::write(&target, "export EXISTING=value\n").unwrap();
        symlink(&target, &link).unwrap();

        install_shell(&context, ShellKind::Zsh, false).unwrap();
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(
            std::fs::read_to_string(target)
                .unwrap()
                .contains(BEGIN_MARKER)
        );
    }

    #[test]
    fn uninstall_restores_bash_files_and_scans_all_login_candidates() {
        let directory = tempfile::tempdir().unwrap();
        let context = Context::at(directory.path());
        let bashrc = directory.path().join(".bashrc");
        let profile = directory.path().join(".profile");
        std::fs::write(&bashrc, "export EXISTING=value").unwrap();
        std::fs::write(&profile, "export PROFILE=value\n").unwrap();
        install_shell(&context, ShellKind::Bash, false).unwrap();
        std::fs::write(
            directory.path().join(".bash_profile"),
            "export LATER=value\n",
        )
        .unwrap();

        uninstall_shell(&context, ShellKind::Bash, false).unwrap();
        assert_eq!(
            std::fs::read_to_string(&bashrc).unwrap(),
            "export EXISTING=value\n"
        );
        assert_eq!(
            std::fs::read_to_string(&profile).unwrap(),
            "export PROFILE=value\n"
        );
        assert_eq!(
            std::fs::read_to_string(directory.path().join(".bash_profile")).unwrap(),
            "export LATER=value\n"
        );
        uninstall_shell(&context, ShellKind::Bash, false).unwrap();
    }

    #[test]
    fn uninstall_planning_errors_do_not_partially_rewrite_other_files() {
        let directory = tempfile::tempdir().unwrap();
        let context = Context::at(directory.path());
        install_shell(&context, ShellKind::Bash, false).unwrap();
        let bashrc = directory.path().join(".bashrc");
        let before = std::fs::read_to_string(&bashrc).unwrap();
        std::fs::write(directory.path().join(".profile"), BEGIN_MARKER).unwrap();

        assert!(uninstall_shell(&context, ShellKind::Bash, false).is_err());
        assert_eq!(std::fs::read_to_string(&bashrc).unwrap(), before);
    }

    #[test]
    fn fish_uninstall_removes_managed_and_legacy_integration_only() {
        let directory = tempfile::tempdir().unwrap();
        let context = Context::at(directory.path());
        install_shell(&context, ShellKind::Fish, false).unwrap();
        let startup = directory.path().join(".config/fish/config.fish");
        std::fs::create_dir_all(startup.parent().unwrap()).unwrap();
        std::fs::write(&startup, "set -gx CUSTOM value\nenvup init fish | source\n").unwrap();

        uninstall_shell(&context, ShellKind::Fish, false).unwrap();
        assert!(
            !directory
                .path()
                .join(".config/fish/conf.d/envup.fish")
                .exists()
        );
        assert_eq!(
            std::fs::read_to_string(&startup).unwrap(),
            "set -gx CUSTOM value\n"
        );
        uninstall_shell(&context, ShellKind::Fish, false).unwrap();
    }

    #[test]
    fn fish_uninstall_rejects_reformatted_managed_blocks_without_writing() {
        for contents in [
            FISH_INTEGRATION.replace('\n', "\r\n"),
            FISH_INTEGRATION.replace("    envup", "  envup"),
            format!(
                "{FISH_INTEGRATION}{}",
                FISH_INTEGRATION.replace('\n', "\r\n")
            ),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let context = Context::at(directory.path());
            let path = directory.path().join(".config/fish/conf.d/envup.fish");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &contents).unwrap();

            let error = uninstall_shell(&context, ShellKind::Fish, false).unwrap_err();
            assert!(error.to_string().contains("unrecognized Fish integration"));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), contents);
        }
    }

    #[test]
    fn fish_uninstall_removes_a_standalone_legacy_integration() {
        let directory = tempfile::tempdir().unwrap();
        let context = Context::at(directory.path());
        let path = directory.path().join(".config/fish/conf.d/envup.fish");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "envup init fish | source\n").unwrap();

        uninstall_shell(&context, ShellKind::Fish, false).unwrap();
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn fish_uninstall_preserves_dedicated_file_symlink() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().unwrap();
        let context = Context::at(directory.path());
        let target = directory.path().join("dotfiles-envup.fish");
        let link = directory.path().join(".config/fish/conf.d/envup.fish");
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::fs::write(&target, FISH_INTEGRATION).unwrap();
        symlink(&target, &link).unwrap();

        uninstall_shell(&context, ShellKind::Fish, false).unwrap();
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "");

        install_shell(&context, ShellKind::Fish, false).unwrap();
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), FISH_INTEGRATION);
    }

    #[cfg(unix)]
    #[test]
    fn uninstall_preserves_startup_symlinks() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().unwrap();
        let context = Context::at(directory.path());
        let target = directory.path().join("actual-zshrc");
        let link = directory.path().join(".zshrc");
        std::fs::write(&target, "export EXISTING=value\n").unwrap();
        symlink(&target, &link).unwrap();
        install_shell(&context, ShellKind::Zsh, false).unwrap();

        uninstall_shell(&context, ShellKind::Zsh, false).unwrap();
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "export EXISTING=value\n"
        );
    }

    #[cfg(windows)]
    #[test]
    fn powershell_profile_prefers_the_active_seven_edition() {
        let mut context = Context::at(r"C:\Users\Test");
        context.powershell_module_path = std::env::join_paths([
            r"C:\Users\Test\Documents\PowerShell\Modules",
            r"C:\Windows\System32\WindowsPowerShell\v1.0\Modules",
        ])
        .ok();
        assert_eq!(
            powershell_profile(&context),
            PathBuf::from(r"C:\Users\Test\Documents\PowerShell\Microsoft.PowerShell_profile.ps1")
        );

        context.powershell_module_path = std::env::join_paths([
            r"C:\Users\Test\Documents\WindowsPowerShell\Modules",
            r"C:\Windows\System32\WindowsPowerShell\v1.0\Modules",
        ])
        .ok();
        assert_eq!(
            powershell_profile(&context),
            PathBuf::from(
                r"C:\Users\Test\Documents\WindowsPowerShell\Microsoft.PowerShell_profile.ps1"
            )
        );
    }

    #[test]
    fn path_check_uses_the_executable_directory() {
        let directory = tempfile::tempdir().unwrap();
        let executable = directory.path().join("bin/envup");
        let mut context = Context::at(directory.path());
        context.path = std::env::join_paths([directory.path().join("bin")]).ok();
        assert!(executable_is_on_path(&context, &executable));
        context.path = std::env::join_paths([directory.path().join("other")]).ok();
        assert!(!executable_is_on_path(&context, &executable));
    }
}
