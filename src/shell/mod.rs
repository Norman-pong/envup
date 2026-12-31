use std::collections::{BTreeMap, BTreeSet};

use clap::ValueEnum;

use crate::config::Config;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ShellKind {
    Fish,
    Bash,
    Zsh,
    #[value(alias = "pwsh")]
    Powershell,
}

impl ShellKind {
    pub fn parse(value: &str) -> Option<Self> {
        Self::from_str(value, true).ok()
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Fish => "fish",
            Self::Bash => "bash",
            Self::Zsh => "zsh",
            Self::Powershell => "powershell",
        }
    }

    pub fn value_candidates() -> Vec<clap_complete::CompletionCandidate> {
        Self::value_variants()
            .iter()
            .filter_map(|kind| kind.to_possible_value())
            .flat_map(|value| {
                value
                    .get_name_and_aliases()
                    .map(|name| {
                        clap_complete::CompletionCandidate::new(name)
                            .help(value.get_help().cloned())
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellSnapshot {
    pub values: BTreeMap<String, String>,
    pub unset: BTreeSet<String>,
}

impl ShellSnapshot {
    pub fn new(config: &Config, previous_keys: &BTreeSet<String>) -> Self {
        Self {
            values: config.variables.clone(),
            unset: previous_keys
                .difference(
                    &config
                        .variables
                        .keys()
                        .chain(config.shares.keys())
                        .cloned()
                        .collect(),
                )
                .cloned()
                .collect(),
        }
    }
}

pub fn integration(shell: ShellKind) -> &'static str {
    match shell {
        ShellKind::Fish => FISH,
        ShellKind::Bash => BASH,
        ShellKind::Zsh => ZSH,
        ShellKind::Powershell => POWERSHELL,
    }
}

pub fn integration_with_completions(shell: ShellKind, completions: &str) -> String {
    let mut output = match shell {
        ShellKind::Zsh => ZSH_COMPLETION_BOOTSTRAP,
        _ => "",
    }
    .to_owned();
    output.push_str(completions);
    output.push_str(integration(shell));
    output
}

pub fn render(shell: ShellKind, snapshot: &ShellSnapshot) -> String {
    let mut output = String::new();
    for (key, value) in &snapshot.values {
        match shell {
            ShellKind::Fish => {
                output.push_str("set -gx ");
                output.push_str(key);
                output.push_str(" '");
                output.push_str(&fish_quote(value));
                output.push_str("';\n");
            }
            ShellKind::Bash | ShellKind::Zsh => {
                output.push_str("export ");
                output.push_str(key);
                output.push_str("='");
                output.push_str(&posix_quote(value));
                output.push_str("';\n");
            }
            ShellKind::Powershell => {
                output.push_str("[Zhimingcool.Envup.NativeMethods]::");
                if value.is_empty() {
                    output.push_str("SetEmpty('");
                    output.push_str(key);
                    output.push_str("');\n");
                } else {
                    output.push_str("Set('");
                    output.push_str(key);
                    output.push_str("','");
                    output.push_str(&powershell_quote(value));
                    output.push_str("');\n");
                }
            }
        }
    }
    for key in &snapshot.unset {
        match shell {
            ShellKind::Fish => {
                output.push_str("set -e ");
                output.push_str(key);
                output.push_str(";\n");
            }
            ShellKind::Bash | ShellKind::Zsh => {
                output.push_str("unset ");
                output.push_str(key);
                output.push_str(";\n");
            }
            ShellKind::Powershell => {
                output.push_str("[Zhimingcool.Envup.NativeMethods]::Remove('");
                output.push_str(key);
                output.push_str("');\n");
            }
        }
    }
    output
}

fn posix_quote(value: &str) -> String {
    value.replace('\'', "'\"'\"'")
}

fn fish_quote(value: &str) -> String {
    value.replace('\\', "\\\\").replace('\'', "\\'")
}

fn powershell_quote(value: &str) -> String {
    value.replace('\'', "''")
}

const ZSH_COMPLETION_BOOTSTRAP: &str = r#"if (( ! $+functions[compdef] )); then
    autoload -Uz compinit && compinit -i -D
fi
"#;

const FISH: &str = r#"function envup
    if test "$argv[1]" = sync; or begin; test "$argv[1]" = secret; and contains -- "$argv[2]" migrate share unshare set unset; end
        if contains -- --dry-run $argv
            command envup $argv
            return $status
        end
    else if not contains -- "$argv[1]" set unset
        command envup $argv
        return $status
    end
    command envup __shell fish $argv | source
    set -l envup_pipestatus $pipestatus
    if test $envup_pipestatus[1] -ne 0
        return $envup_pipestatus[1]
    end
    return $envup_pipestatus[2]
end
command envup __shell fish | source
set -l envup_pipestatus $pipestatus
if test $envup_pipestatus[1] -ne 0
    false
else if test $envup_pipestatus[2] -ne 0
    false
end
"#;

const BASH: &str = r#"envup() {
    case "${1-}:${2-}" in
        set:*|unset:*|sync:*|secret:migrate|secret:share|secret:unshare|secret:set|secret:unset)
            if [ "$1" = sync ] || [ "$1" = secret ]; then
                local envup_arg
                for envup_arg in "$@"; do
                    if [ "$envup_arg" = --dry-run ]; then
                        command envup "$@"
                        return $?
                    fi
                done
            fi
            local envup_output envup_status
            envup_output="$(command envup __shell bash "$@")"
            envup_status=$?
            if [ "$envup_status" -eq 0 ]; then
                eval "$envup_output"
                envup_status=$?
            fi
            return "$envup_status"
            ;;
        *)
            command envup "$@"
            ;;
    esac
}
if envup_output="$(command envup __shell bash)"; then
    eval "$envup_output"
    envup_status=$?
else
    envup_status=$?
fi
unset envup_output
if [ "$envup_status" -eq 0 ]; then
    unset envup_status
else
    unset envup_status
    false
fi
"#;

const ZSH: &str = r#"envup() {
    case "${1-}:${2-}" in
        set:*|unset:*|sync:*|secret:migrate|secret:share|secret:unshare|secret:set|secret:unset)
            if [ "$1" = sync ] || [ "$1" = secret ]; then
                local envup_arg
                for envup_arg in "$@"; do
                    if [ "$envup_arg" = --dry-run ]; then
                        command envup "$@"
                        return $?
                    fi
                done
            fi
            local envup_output envup_status
            envup_output="$(command envup __shell zsh "$@")"
            envup_status=$?
            if [ "$envup_status" -eq 0 ]; then
                eval "$envup_output"
                envup_status=$?
            fi
            return "$envup_status"
            ;;
        *)
            command envup "$@"
            ;;
    esac
}
if envup_output="$(command envup __shell zsh)"; then
    eval "$envup_output"
    envup_status=$?
else
    envup_status=$?
fi
unset envup_output
if [ "$envup_status" -eq 0 ]; then
    unset envup_status
else
    unset envup_status
    false
fi
"#;

const POWERSHELL: &str = r#"$envupNativeType = [System.Management.Automation.PSTypeName]'Zhimingcool.Envup.NativeMethods'
if ($null -eq $envupNativeType.Type) {
    $envupNativeSource = @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
namespace Zhimingcool.Envup {
    public static class NativeMethods {
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern bool SetEnvironmentVariableW(string name, string value);
        public static void Set(string name, string value) {
            if (value == null) {
                throw new ArgumentNullException("value");
            }
            SetCore(name, value);
        }
        public static void SetEmpty(string name) {
            SetCore(name, String.Empty);
        }
        public static void Remove(string name) {
            SetCore(name, null);
        }
        private static void SetCore(string name, string value) {
            if (Environment.OSVersion.Platform == PlatformID.Win32NT) {
                if (!SetEnvironmentVariableW(name, value)) {
                    throw new Win32Exception(Marshal.GetLastWin32Error());
                }
            } else {
                Environment.SetEnvironmentVariable(name, value, EnvironmentVariableTarget.Process);
            }
        }
    }
}
'@
    Add-Type -TypeDefinition $envupNativeSource -ErrorAction Stop
}
Remove-Variable envupNativeType, envupNativeSource -ErrorAction SilentlyContinue
function envup {
    $OutputEncoding = [Text.UTF8Encoding]::new($false)
    $envupSecret = $args.Count -ge 2 -and $args[0] -eq 'secret' -and $args[1] -in @('migrate', 'share', 'unshare', 'set', 'unset')
    if ($args.Count -gt 0 -and ($args[0] -in @('set', 'unset') -or (($args[0] -eq 'sync' -or $envupSecret) -and -not ($args -ccontains '--dry-run')))) {
        $envupCommand = (Get-Command envup -CommandType Application | Select-Object -First 1).Source
        if ($args[0] -eq 'set' -and $args.Count -eq 4 -and $args[2] -ceq '--' -and $null -ne $args[3] -and $args[1] -match '^[A-Za-z_][A-Za-z0-9_]*$') {
            $envupOutput = $args[3] | & $envupCommand __shell-base64 powershell set $args[1] --stdin
        } elseif ($args[0] -eq 'set' -and $args.Count -ge 2 -and $args[1] -match '^[A-Za-z_][A-Za-z0-9_]*$' -and -not ($args -ccontains '--stdin')) {
            $envupSetArguments = @()
            $envupValue = $null
            $envupValueCount = 0
            $envupLiteral = $false
            $envupInvalid = $false
            for ($envupIndex = 2; $envupIndex -lt $args.Count; $envupIndex++) {
                $envupArgument = $args[$envupIndex]
                if (-not $envupLiteral -and $envupArgument -ceq '--') {
                    $envupLiteral = $true
                } elseif (-not $envupLiteral -and $envupArgument -cin @('--note', '--env', '--project')) {
                    if ($envupIndex + 1 -ge $args.Count) {
                        $envupInvalid = $true
                        break
                    }
                    $envupNote = $args[$envupIndex + 1]
                    if ($null -eq $envupNote) {
                        $envupInvalid = $true
                        break
                    }
                    if ($envupNote.Length -eq 0) {
                        $envupSetArguments += ($envupArgument + '=')
                    } else {
                        $envupSetArguments += @($envupArgument, $envupNote)
                    }
                    $envupIndex++
                } elseif (-not $envupLiteral -and $envupArgument -cmatch '^--(note|env|project)=') {
                    $envupSetArguments += $envupArgument
                } elseif ($null -eq $envupArgument) {
                    $envupInvalid = $true
                    break
                } else {
                    $envupValue = $envupArgument
                    $envupValueCount++
                }
            }
            if ($envupInvalid -or $envupValueCount -gt 1) {
                $envupOutput = & $envupCommand __shell-base64 powershell @args
            } elseif ($envupValueCount -eq 1) {
                $envupOutput = $envupValue | & $envupCommand __shell-base64 powershell set $args[1] --stdin @envupSetArguments
            } else {
                $envupOutput = & $envupCommand __shell-base64 powershell set $args[1] @envupSetArguments
            }
        } elseif (($args[0] -eq 'set' -or $envupSecret) -and ($args -ccontains '--stdin') -and $MyInvocation.ExpectingInput) {
            $envupOutput = $input | & $envupCommand __shell-base64 powershell @args
        } else {
            $envupOutput = & $envupCommand __shell-base64 powershell @args
        }
        $envupStatus = $LASTEXITCODE
        if ($envupStatus -eq 0 -and $null -ne $envupOutput) {
            try {
                $envupScript = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String(($envupOutput | Out-String)))
                Invoke-Expression $envupScript
                if (-not $?) {
                    $envupStatus = 1
                }
            } catch {
                $envupStatus = 1
            }
        }
        $global:LASTEXITCODE = $envupStatus
    } elseif ($MyInvocation.ExpectingInput) {
        $input | & (Get-Command envup -CommandType Application | Select-Object -First 1).Source @args
    } else {
        & (Get-Command envup -CommandType Application | Select-Object -First 1).Source @args
    }
}
$envupCommand = (Get-Command envup -CommandType Application | Select-Object -First 1).Source
$envupOutput = & $envupCommand __shell-base64 powershell
$envupStatus = $LASTEXITCODE
if ($envupStatus -eq 0 -and $null -ne $envupOutput) {
    try {
        $envupScript = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String(($envupOutput | Out-String)))
        Invoke-Expression $envupScript
        if (-not $?) {
            $envupStatus = 1
        }
    } catch {
        $envupStatus = 1
    }
}
$global:LASTEXITCODE = $envupStatus
Remove-Variable envupCommand, envupOutput, envupStatus, envupScript -ErrorAction SilentlyContinue
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> ShellSnapshot {
        let mut config = Config::default();
        config
            .variables
            .insert("EDITOR".to_owned(), "a'b $HOME `x` $(x)\n世界".to_owned());
        let previous = BTreeSet::from(["OLD".to_owned()]);
        ShellSnapshot::new(&config, &previous)
    }

    #[test]
    fn posix_payload_quotes_command_substitution_as_data() {
        let output = render(ShellKind::Bash, &snapshot());
        assert!(output.contains("'\"'\"'"));
        assert!(output.contains("$(x)"));
        assert!(output.ends_with("unset OLD;\n"));
    }

    #[test]
    fn fish_payload_escapes_quotes_and_backslashes() {
        let output = render(ShellKind::Fish, &snapshot());
        assert!(output.contains("set -gx EDITOR 'a\\'b $HOME"));
        assert!(output.contains("set -e OLD;"));
    }

    #[test]
    fn powershell_payload_doubles_single_quotes() {
        let mut snapshot = snapshot();
        snapshot.values.insert("EMPTY".to_owned(), String::new());
        let output = render(ShellKind::Powershell, &snapshot);
        assert!(output.contains("[Zhimingcool.Envup.NativeMethods]::Set('EDITOR'"));
        assert!(output.contains("[Zhimingcool.Envup.NativeMethods]::SetEmpty('EMPTY')"));
        assert!(output.contains("'a''b $HOME `x` $(x)"));
        assert!(output.contains("[Zhimingcool.Envup.NativeMethods]::Remove('OLD')"));
    }

    #[test]
    fn all_supported_shells_have_integration() {
        for shell in [
            ShellKind::Fish,
            ShellKind::Bash,
            ShellKind::Zsh,
            ShellKind::Powershell,
        ] {
            assert!(integration(shell).contains("__shell"));
        }
    }
}
