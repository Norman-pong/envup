use crate::config::{Paths, write_derived};
use crate::error::{Error, Result, io};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

const NAME: &str = "envup-session.service";
const LINK: &str = "../envup-session.service";

pub(super) struct Unit {
    file: PathBuf,
    link: PathBuf,
    header: String,
}

fn quote(path: &Path) -> Result<String> {
    let path =
        std::path::absolute(path).map_err(|_| Error::Message("invalid service path".into()))?;
    let text = path
        .to_str()
        .filter(|s| !s.chars().any(char::is_control))
        .ok_or_else(|| Error::Message("invalid service path".into()))?;
    Ok(text
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%"))
}

fn conflict() -> Error {
    Error::Message("refusing to replace a different or unmanaged envup session service".into())
}

impl Unit {
    pub(super) fn new(paths: &Paths) -> Result<Self> {
        let root = paths.root();
        let folder = root.parent().unwrap_or(root).join("systemd/user");
        let config = quote(root)?;
        Ok(Self {
            file: folder.join(NAME),
            link: folder.join("default.target.wants").join(NAME),
            header: format!(
                "[Unit]\nDescription=Restore envup user session\nAfter=dbus.socket\n\n[Service]\nType=exec\nEnvironment=\"ENVUP_CONFIG_DIR={config}\"\n"
            ),
        })
    }

    fn contents(&self, exe: &Path) -> Result<String> {
        Ok(format!(
            "{}ExecStart=:\"{}\" __restore\n",
            self.header,
            quote(exe)?
        ))
    }

    fn inspect(&self) -> Result<(Option<String>, bool)> {
        let file = match fs::symlink_metadata(&self.file) {
            Ok(m) if m.file_type().is_file() => {
                let raw = fs::read_to_string(&self.file)
                    .map_err(|e| io("cannot read session service", &self.file, e))?;
                let tail = raw.strip_prefix(&self.header).ok_or_else(conflict)?;
                if !tail.starts_with("ExecStart=:\"/")
                    || tail.lines().count() != 1
                    || !tail.ends_with("\" __restore\n")
                {
                    return Err(conflict());
                }
                Some(raw)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            _ => return Err(conflict()),
        };
        let linked = match fs::read_link(&self.link) {
            Ok(target) if target == Path::new(LINK) && file.is_some() => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            _ => return Err(conflict()),
        };
        Ok((file, linked))
    }

    pub(super) fn validate(&self) -> Result<()> {
        self.inspect().map(|_| ())
    }

    pub(super) fn matches(&self, exe: Option<&Path>) -> Result<bool> {
        let (file, linked) = self.inspect()?;
        Ok(match exe {
            Some(exe) => linked && file == Some(self.contents(exe)?),
            None => file.is_none() && !linked,
        })
    }

    pub(super) fn apply(&self, exe: Option<&Path>) -> Result<bool> {
        let (file, linked) = self.inspect()?;
        if let Some(exe) = exe {
            let changed = write_derived(&self.file, self.contents(exe)?.as_bytes(), 0o600)?;
            if !linked {
                fs::create_dir_all(self.link.parent().unwrap())
                    .and_then(|()| symlink(LINK, &self.link))
                    .map_err(|e| io("cannot enable session service", &self.link, e))?;
            }
            return Ok(changed || !linked);
        }
        if linked {
            fs::remove_file(&self.link)
                .map_err(|e| io("cannot disable session service", &self.link, e))?;
        }
        if file.is_some() {
            fs::remove_file(&self.file)
                .map_err(|e| io("cannot remove session service", &self.file, e))?;
        }
        Ok(file.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn login_unit_preserves_config_escapes_paths_and_refuses_other_owners() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::from_root(dir.path().join("app %t $HOME \"'"));
        let unit = Unit::new(&paths).unwrap();
        let exe = Path::new("/test/cli with %n $VAR");
        assert!(unit.matches(None).unwrap());
        assert!(unit.apply(Some(exe)).unwrap());
        assert!(unit.matches(Some(exe)).unwrap());
        let body = fs::read_to_string(&unit.link).unwrap();
        assert!(body.contains("app %%t $HOME \\\"'"));
        assert!(body.contains("ExecStart=:\"/test/cli with %%n $VAR\" __restore"));
        assert!(!unit.apply(Some(exe)).unwrap());
        let other = Unit::new(&Paths::from_root(dir.path().join("other"))).unwrap();
        assert!(other.validate().is_err());
        assert!(other.apply(None).is_err());
        assert!(unit.apply(None).unwrap());
        assert!(!unit.apply(None).unwrap());
        fs::write(&unit.file, "other").unwrap();
        assert!(unit.apply(Some(exe)).is_err());
        assert!(unit.apply(None).is_err());
        assert_eq!(fs::read_to_string(&unit.file).unwrap(), "other");
        assert!(quote(Path::new("/tmp/a\nExecStart=/tmp/b")).is_err());
    }
}
