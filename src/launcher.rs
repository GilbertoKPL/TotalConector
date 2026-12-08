use std::{
    env,
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, redirect};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use zip::ZipArchive;

use crate::{
    catalog::{ArchivePack, Catalog},
    progress::{Progress, ProgressSender},
};

const MAX_DOWNLOAD: u64 = 2 * 1024 * 1024 * 1024;
const MAX_EXTRACTED: u64 = 8 * 1024 * 1024 * 1024;
const MAX_CATALOG: usize = 256 * 1024;

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountMode {
    #[default]
    Microsoft,
    Offline,
}

impl AccountMode {
    pub fn launcher_name(self) -> &'static str {
        match self {
            Self::Microsoft => "Prism Launcher",
            Self::Offline => "Freesm Launcher",
        }
    }

    fn launcher_paths(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Microsoft => ("PRISM_LAUNCHER", "PrismLauncher", "prismlauncher"),
            Self::Offline => ("FREESM_LAUNCHER", "FreesmLauncher", "freesmlauncher"),
        }
    }

    pub fn find_launcher(self) -> Option<PathBuf> {
        let (variable, folder, binary) = self.launcher_paths();
        let executable = format!("{binary}{}", env::consts::EXE_SUFFIX);
        let candidates = [
            env::var_os(variable).map(PathBuf::from),
            env::var_os("LOCALAPPDATA").map(|base| {
                PathBuf::from(base)
                    .join("Programs")
                    .join(folder)
                    .join(&executable)
            }),
            env::var_os("ProgramFiles")
                .map(|base| PathBuf::from(base).join(folder).join(&executable)),
            env::var_os("ProgramFiles(x86)")
                .map(|base| PathBuf::from(base).join(folder).join(&executable)),
            env::current_exe()
                .ok()
                .map(|path| path.with_file_name(&executable)),
        ];
        let path = env::var_os("PATH").unwrap_or_default();
        candidates
            .into_iter()
            .flatten()
            .chain(env::split_paths(&path).map(|dir| dir.join(&executable)))
            .find(|path| path.is_file())
    }

    pub fn data_dir(self) -> Result<PathBuf> {
        let local = env::var_os("LOCALAPPDATA").or_else(|| env::var_os("XDG_DATA_HOME"));
        let base = local
            .map(PathBuf::from)
            .or_else(|| env::home_dir().map(|home| home.join(".local/share")))
            .context("Não foi possível localizar a pasta de dados do usuário")?;
        let profile_dir = match self {
            Self::Microsoft => "Prism",
            Self::Offline => "Freesm",
        };
        Ok(base.join("TotalConector").join(profile_dir))
    }
}

pub fn http_client() -> Result<Client> {
    Ok(Client::builder()
        .https_only(true)
        .redirect(redirect::Policy::limited(5))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(45))
        .user_agent(concat!("TotalConector/", env!("CARGO_PKG_VERSION")))
        .build()?)
}

pub async fn remote_catalog(client: &Client, url: &str) -> Result<Catalog> {
    let url = crate::catalog::UrlValue::try_from(url.to_owned())?;
    fetch_catalog(client, url.as_url()).await
}

pub async fn fetch_catalog(client: &Client, url: &url::Url) -> Result<Catalog> {
    let mut response = client
        .get(url.clone())
        .timeout(Duration::from_secs(8))
        .send()
        .await?
        .error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            bytes.len() + chunk.len() <= MAX_CATALOG,
            "Catálogo excede o tamanho máximo"
        );
        bytes.extend_from_slice(&chunk);
    }
    Catalog::parse(&bytes)
}

pub async fn install_archive(
    client: &Client,
    root: &Path,
    server_id: &str,
    pack: &ArchivePack,
    progress: &ProgressSender,
) -> Result<String> {
    let instance_id = format!("{server_id}-{}", &pack.sha256[..16]);
    let instances = root.join("instances");
    let destination = instances.join(&instance_id);
    if destination.exists() {
        ensure!(
            is_instance(&destination),
            "A pasta da instância está incompleta: {}",
            destination.display()
        );
        return Ok(instance_id);
    }

    fs::create_dir_all(&instances).context("Não foi possível criar a pasta de instâncias")?;
    let staging = tempfile::Builder::new()
        .prefix(".download-")
        .tempdir_in(root)
        .context("Não foi possível criar a pasta temporária do modpack")?;
    let archive = staging.path().join("modpack.zip");
    download(client, pack, &archive, progress).await?;
    Progress::stage(progress, "install");

    tokio::task::spawn_blocking(move || {
        let extracted = staging.path().join("instance");
        fs::create_dir(&extracted)?;
        extract(&archive, &extracted, MAX_EXTRACTED)
            .context("Não foi possível extrair o modpack")?;
        ensure!(
            is_instance(&extracted),
            "O ZIP precisa conter instance.cfg e mmc-pack.json na raiz"
        );
        match fs::rename(&extracted, &destination) {
            Ok(()) => Ok(instance_id),
            Err(_) if is_instance(&destination) => Ok(instance_id),
            Err(error) => Err(error).context("Não foi possível instalar a instância"),
        }
    })
    .await?
}

async fn download(
    client: &Client,
    pack: &ArchivePack,
    archive: &Path,
    progress: &ProgressSender,
) -> Result<()> {
    let mut response = client
        .get(pack.url.as_url().clone())
        .send()
        .await
        .context("Falha ao baixar o modpack do GitHub")?
        .error_for_status()
        .context("O GitHub recusou o download. Confirme se o ZIP está público")?;
    ensure!(
        response.content_length().unwrap_or(0) <= MAX_DOWNLOAD,
        "O modpack excede 2 GiB"
    );
    Progress::downloading(progress, response.content_length().unwrap_or(0), 1);
    let mut file = tokio::fs::File::create(archive).await?;
    let mut digest = Sha256::new();
    let mut size = 0;
    while let Some(chunk) = response.chunk().await.context("Download interrompido")? {
        size += chunk.len() as u64;
        ensure!(size <= MAX_DOWNLOAD, "O modpack excede 2 GiB");
        digest.update(&chunk);
        file.write_all(&chunk).await?;
        Progress::received(progress, chunk.len(), "modpack.zip");
    }
    file.flush().await?;
    ensure!(
        format!("{:x}", digest.finalize()) == pack.sha256,
        "SHA-256 diferente do publicado. O modpack foi descartado"
    );
    Progress::file_finished(progress);
    Ok(())
}

fn is_instance(path: &Path) -> bool {
    path.join("instance.cfg").is_file() && path.join("mmc-pack.json").is_file()
}

pub fn extract(path: &Path, destination: &Path, max_size: u64) -> Result<()> {
    let mut zip = ZipArchive::new(File::open(path)?)?;
    let mut remaining = max_size;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        let relative = entry
            .enclosed_name()
            .context("Caminho inválido dentro do ZIP")?;
        if entry.is_symlink() || relative.to_string_lossy().contains(':') {
            bail!("Entrada inválida dentro do ZIP");
        }
        let target = destination.join(relative);
        if entry.is_dir() {
            fs::create_dir_all(target)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        ensure!(entry.size() <= remaining, "O ZIP extraído excede o limite");
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(target)?;
        use std::io::Read;
        let copied = io::copy(&mut (&mut entry).take(remaining + 1), &mut file)?;
        ensure!(copied <= remaining, "O ZIP extraído excede o limite");
        remaining -= copied;
    }
    Ok(())
}

pub fn play(
    executable: &Path,
    root: &Path,
    instance_id: &str,
    address: Option<&str>,
    nickname: Option<&str>,
) -> Result<std::process::Child> {
    let mut command = Command::new(executable);
    command
        .arg("--dir")
        .arg(root)
        .arg("--launch")
        .arg(instance_id);
    if let Some(address) = address {
        command.arg("--server").arg(address);
    }
    if let Some(nickname) = nickname {
        command
            .arg("--profile")
            .arg(nickname)
            .arg("--offline")
            .arg(nickname);
    }
    command
        .spawn()
        .context("Não foi possível iniciar o launcher do Minecraft")
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use zip::{ZipWriter, write::SimpleFileOptions};

    use super::*;

    fn write_zip(path: &Path, entries: &[(&str, &str)]) -> Result<()> {
        let mut archive = ZipWriter::new(File::create(path)?);
        for &(name, content) in entries {
            let options =
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            archive.start_file(name, options)?;
            archive.write_all(content.as_bytes())?;
        }
        archive.finish()?;
        Ok(())
    }

    #[test]
    fn extracts_prism_instance_with_game_files() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let zip = folder.path().join("test.zip");
        write_zip(
            &zip,
            &[
                ("instance.cfg", "name=Totalcraft V1"),
                ("mmc-pack.json", "{}"),
                (".minecraft/config/mod.txt", "enabled=true"),
            ],
        )?;
        let instance = folder.path().join("instance");
        extract(&zip, &instance, MAX_EXTRACTED)?;
        assert!(is_instance(&instance));
        assert_eq!(
            fs::read_to_string(instance.join(".minecraft/config/mod.txt"))?,
            "enabled=true"
        );
        Ok(())
    }

    #[test]
    fn rejects_entries_outside_the_instance() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let zip = folder.path().join("test.zip");
        let instance = folder.path().join("instance");
        fs::create_dir(&instance)?;
        write_zip(&zip, &[("../outside.txt", "invalid entry")])?;
        assert!(extract(&zip, &instance, MAX_EXTRACTED).is_err());
        assert!(!folder.path().join("outside.txt").exists());
        Ok(())
    }
}
