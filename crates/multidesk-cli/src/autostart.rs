//! Iniciar o multidesk em segundo plano ao entrar na sessão do usuário.
//!
//! - Windows: valor `multidesk` em `HKCU\...\CurrentVersion\Run` (via `reg.exe`).
//! - Linux: `~/.config/autostart/multidesk.desktop` (XDG autostart).
//!
//! Nos dois casos o comando registrado é `multidesk --config <arquivo> start --quiet`.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

/// Linha de comando registrada para o início automático.
fn command_line(exe: &Path, config_path: &Path) -> String {
    format!("\"{}\" --config \"{}\" start --quiet", exe.display(), config_path.display())
}

fn current_exe() -> Result<PathBuf> {
    std::env::current_exe().context("localizando o executável do multidesk")
}

#[cfg(windows)]
mod imp {
    use std::process::{Command, Stdio};

    use super::*;

    const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE: &str = "multidesk";

    fn reg(args: &[&str]) -> Result<bool> {
        let mut cmd = Command::new("reg");
        cmd.args(args).stdout(Stdio::null()).stderr(Stdio::null());
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        Ok(cmd.status().context("executando reg.exe")?.success())
    }

    pub fn enable(config_path: &Path) -> Result<()> {
        let line = command_line(&current_exe()?, config_path);
        if !reg(&["add", RUN_KEY, "/v", VALUE, "/t", "REG_SZ", "/d", &line, "/f"])? {
            bail!("não foi possível gravar a chave de inicialização do Windows");
        }
        Ok(())
    }

    pub fn disable() -> Result<()> {
        if is_enabled()? && !reg(&["delete", RUN_KEY, "/v", VALUE, "/f"])? {
            bail!("não foi possível remover a chave de inicialização do Windows");
        }
        Ok(())
    }

    pub fn is_enabled() -> Result<bool> {
        reg(&["query", RUN_KEY, "/v", VALUE])
    }

    pub fn location() -> String {
        format!(r"{RUN_KEY}\{VALUE}")
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    fn desktop_file() -> Result<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .context("pasta de configuração do usuário indisponível")?;
        Ok(base.join("autostart").join("multidesk.desktop"))
    }

    pub fn enable(config_path: &Path) -> Result<()> {
        if cfg!(target_os = "macos") {
            bail!("início automático ainda não suportado no macOS");
        }
        let path = desktop_file()?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("criando {}", dir.display()))?;
        }
        let text = format!(
            "[Desktop Entry]\nType=Application\nName=multidesk (segundo plano)\n\
             Comment=Compartilhamento de mouse, teclado e áudio\nExec={}\nIcon=multidesk\n\
             Terminal=false\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n",
            command_line(&current_exe()?, config_path)
        );
        std::fs::write(&path, text).with_context(|| format!("gravando {}", path.display()))
    }

    pub fn disable() -> Result<()> {
        let path = desktop_file()?;
        if path.exists() {
            std::fs::remove_file(&path).with_context(|| format!("removendo {}", path.display()))?;
        }
        Ok(())
    }

    pub fn is_enabled() -> Result<bool> {
        Ok(desktop_file()?.is_file())
    }

    pub fn location() -> String {
        desktop_file().map(|p| p.display().to_string()).unwrap_or_default()
    }
}

pub use imp::{disable, enable, is_enabled, location};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_line_quotes_paths_with_spaces() {
        let line = command_line(
            Path::new(r"C:\Program Files\multidesk\multidesk.exe"),
            Path::new(r"C:\Users\Ana Maria\AppData\Roaming\multidesk\config\multidesk.toml"),
        );
        assert_eq!(
            line,
            r#""C:\Program Files\multidesk\multidesk.exe" --config "C:\Users\Ana Maria\AppData\Roaming\multidesk\config\multidesk.toml" start --quiet"#
        );
    }
}
