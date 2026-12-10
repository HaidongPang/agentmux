use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

#[derive(Clone)]
pub struct Paths {
    pub directory: PathBuf,
}
impl Paths {
    pub fn discover() -> Result<Self> {
        let home = env::var_os("HOME").context("home directory unavailable")?;
        ensure!(
            Path::new(&home).is_absolute(),
            "home directory must be absolute"
        );
        Ok(Self {
            directory: PathBuf::from(home).join(".agentmux"),
        })
    }
    pub fn socket(&self) -> PathBuf {
        self.directory.join("agentmux.sock")
    }
    pub fn load<T: serde::de::DeserializeOwned + Default>(
        &self,
        name: &str,
        explicit: Option<&Path>,
    ) -> Result<(T, PathBuf)> {
        let path = explicit
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.directory.join(name));
        let settings = match fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text)
                .with_context(|| format!("invalid configuration {}", path.display()))?,
            Err(e) if explicit.is_none() && e.kind() == ErrorKind::NotFound => T::default(),
            Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
        };
        let parent = std::path::absolute(&path)?
            .parent()
            .context("configuration requires a parent directory")?
            .to_owned();
        Ok((settings, parent))
    }
}
