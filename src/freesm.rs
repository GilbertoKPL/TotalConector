use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail, ensure};
use md5::{Digest, Md5};
use serde_json::{Value, json};
use sha2::Sha256;
use tokio::io::AsyncWriteExt;

use crate::{
    launcher,
    progress::{Progress, ProgressSender},
};

const VERSION: &str = "2.3.2";

pub fn valid_nickname(nickname: &str) -> bool {
    (3..=16).contains(&nickname.len())
        && nickname
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == b'_')
}

pub fn lock_profile(root: &Path) -> Result<File> {
    fs::create_dir_all(root)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join(".totalconector-freesm.lock"))?;
    lock.try_lock().context(
        "O Freesm já está em uso. Feche o jogo e o launcher antes de iniciar outra sessão.",
    )?;
    Ok(lock)
}

pub async fn executable(
    client: &reqwest::Client,
    root: &Path,
    progress: &ProgressSender,
) -> Result<PathBuf> {
    let (target, size, hash) = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => (
            "w64",
            47_985_256,
            "80caf72cdee3eee549fe720a7bc2eac23044593ad8b3836e5b4e7018b6670f41",
        ),
        ("windows", "aarch64") => (
            "arm64",
            46_153_020,
            "fbb0128d731ced0ae9c9daefb4e77a24527e9ecc57033ea1df0e1ad355b589bb",
        ),
        _ => bail!("O download automático do Freesm está disponível para Windows de 64 bits."),
    };
    let filename = format!("FreesmLauncher-Windows-MinGW-{target}-Portable-{VERSION}.zip");
    let url = format!(
        "https://github.com/FreesmTeam/FreesmLauncher/releases/download/{VERSION}/{filename}"
    );
    install_portable(
        client,
        root,
        Package {
            folder: &format!("freesm-{VERSION}-{target}"),
            executable: "freesmlauncher.exe",
            url: &url,
            size,
            hash,
            name: "Freesm",
            downloading: "launcher_download",
            installing: "launcher_install",
        },
        progress,
    )
    .await
}

struct Package<'a> {
    folder: &'a str,
    executable: &'a str,
    url: &'a str,
    size: u64,
    hash: &'a str,
    name: &'static str,
    downloading: &'static str,
    installing: &'static str,
}

async fn install_portable(
    client: &reqwest::Client,
    root: &Path,
    package: Package<'_>,
    progress: &ProgressSender,
) -> Result<PathBuf> {
    let Package {
        folder,
        executable,
        url,
        size,
        hash,
        name,
        downloading,
        installing,
    } = package;
    let base = root.join(".launcher");
    let installed = base.join(folder);
    let relative_binary = PathBuf::from(executable);
    let binary = installed.join(&relative_binary);
    if binary.is_file() {
        return Ok(binary);
    }

    fs::create_dir_all(&base)?;
    let staging = tempfile::tempdir_in(&base)?;
    let filename = url.rsplit('/').next().unwrap();
    Progress::transfer(progress, downloading, size, 1);
    let mut response = client
        .get(url)
        .send()
        .await?
        .error_for_status()
        .with_context(|| format!("Falha ao baixar {name}"))?;
    let archive_path = staging.path().join("package.zip");
    let mut archive = tokio::fs::File::create(&archive_path).await?;
    let mut received = 0;
    let mut digest = Sha256::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .with_context(|| format!("Download de {name} interrompido"))?
    {
        received += chunk.len() as u64;
        ensure!(
            received <= size,
            "O ZIP de {name} excede o tamanho publicado"
        );
        archive.write_all(&chunk).await?;
        digest.update(&chunk);
        Progress::received(progress, chunk.len(), filename);
    }
    archive.flush().await?;
    drop(archive);
    ensure!(
        received == size && format!("{:x}", digest.finalize()) == hash,
        "O ZIP de {name} não corresponde ao publicado"
    );
    Progress::file_finished(progress);
    Progress::stage(progress, installing);
    tokio::task::spawn_blocking(move || {
        let unpacked = staging.path().join("portable");
        launcher::extract(&archive_path, &unpacked, 256 * 1024 * 1024)
            .with_context(|| format!("Falha ao extrair {name}"))?;
        ensure!(
            unpacked.join(relative_binary).is_file(),
            "Executável ausente no ZIP de {name}"
        );
        fs::rename(unpacked, &installed).with_context(|| format!("Falha ao instalar {name}"))?;
        Ok(binary)
    })
    .await?
}

pub async fn prepare_legacy_java(
    client: &reqwest::Client,
    root: &Path,
    instance: &str,
    progress: &ProgressSender,
) -> Result<()> {
    let path = root.join("instances").join(instance).join("instance.cfg");
    let config = fs::read_to_string(&path).context("Falha ao ler as configurações da instância")?;
    let general = |key: &str| {
        config
            .lines()
            .filter(|line| line.trim() != "[General]")
            .take_while(|line| !line.trim().starts_with('['))
            .filter_map(|line| line.split_once('='))
            .find_map(|(name, value)| (name == key).then_some(value))
    };
    if general("OverrideJavaLocation") == Some("true")
        && general("JavaVersion").is_some_and(|version| version.starts_with("1.8."))
        && general("JavaPath").is_some_and(|java| Path::new(java).is_file())
    {
        return Ok(());
    }
    let java = install_portable(client, root, Package {
        folder: "temurin-jre-8u514",
        executable: "jdk8u514-b01-jre/bin/javaw.exe",
        url: "https://github.com/adoptium/temurin8-binaries/releases/download/jdk8u514-b01/OpenJDK8U-jre_x64_windows_hotspot_8u514b01.zip",
        size: 40_149_424,
        hash: "24c1162da5716dc261a57544a9a97ab302f5b3bd425ebea68769a39a29af3efe",
        name: "Java 8",
        downloading: "java_download",
        installing: "java_install",
    }, progress).await?;
    let java = java
        .to_str()
        .context("Caminho do Java inválido")?
        .replace('\\', "/");
    let mut updated =
        format!("[General]\nJavaPath={java}\nOverrideJavaLocation=true\nAutomaticJava=false\n");
    let mut section = "General";
    for line in config.lines() {
        if let Some(name) = line
            .trim()
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        {
            section = name;
            if name == "General" {
                continue;
            }
        }
        let managed = line.split_once('=').is_some_and(|(key, _)| {
            matches!(
                key,
                "JavaPath"
                    | "OverrideJavaLocation"
                    | "AutomaticJava"
                    | "JavaVersion"
                    | "JavaSignature"
                    | "JavaVendor"
                    | "JavaArchitecture"
                    | "JavaRealArchitecture"
            )
        });
        if section != "General" || !managed {
            updated.push_str(line);
            updated.push('\n');
        }
    }
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    file.write_all(updated.as_bytes())?;
    file.persist(path)
        .context("Falha ao configurar o Java da instância")?;
    Ok(())
}

pub fn prepare_profile(root: &Path, nickname: &str) -> Result<()> {
    ensure!(valid_nickname(nickname), "Nick de Minecraft inválido");
    let config = root.join("freesmlauncher.cfg");
    if !config.exists() {
        let mut file = tempfile::NamedTempFile::new_in(root)?;
        file.write_all(
            concat!(
                "[General]\n",
                "Language=pt_BR\n",
                "AutomaticJavaDownload=true\n",
                "AutomaticJavaSwitch=true\n",
                "FlameKeyShouldBeFetchedOnStartup=false\n",
                "CloseAfterLaunch=true\n",
                "QuitAfterGameStop=true\n"
            )
            .as_bytes(),
        )?;
        match file.persist_noclobber(config) {
            Ok(_) => (),
            Err(error) if error.error.kind() == ErrorKind::AlreadyExists => (),
            Err(error) => {
                return Err(error).context("Falha ao preparar as configurações do Freesm");
            }
        }
    }

    let path = root.join("accounts.json");
    let mut data: Value = match fs::read(&path) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).context("Lista de contas do Freesm inválida")?
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            json!({"formatVersion": 3, "accounts": []})
        }
        Err(error) => return Err(error).context("Falha ao ler as contas do Freesm"),
    };
    ensure!(
        data["formatVersion"] == 3,
        "Formato de contas do Freesm incompatível"
    );
    let accounts = data["accounts"]
        .as_array_mut()
        .context("Lista de contas do Freesm inválida")?;
    let matches_nickname = |account: &Value| account["profile"]["name"] == nickname;
    let account_index = accounts
        .iter()
        .position(|account| account["type"] == "Offline" && matches_nickname(account));
    let first_match = accounts.iter().position(matches_nickname);
    if let Some(index) = account_index {
        let first_match = first_match.unwrap();
        if index == first_match {
            return Ok(());
        }
        let account = accounts.remove(index);
        accounts.insert(first_match, account);
    } else {
        let active = !accounts.iter().any(|account| account["active"] == true);
        accounts.insert(
            first_match.unwrap_or(accounts.len()),
            offline_account(nickname, active)?,
        );
    }
    let mut file = tempfile::NamedTempFile::new_in(root)?;
    serde_json::to_writer_pretty(&mut file, &data)?;
    file.persist(path)
        .context("Falha ao salvar o perfil offline do Freesm")?;
    Ok(())
}

fn offline_account(nickname: &str, active: bool) -> Result<Value> {
    let mut id = Md5::digest(format!("OfflinePlayer:{nickname}"));
    id[6] = (id[6] & 0x0f) | 0x30;
    id[8] = (id[8] & 0x3f) | 0x80;
    let id = format!("{id:x}");
    let issued = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    Ok(json!({
        "type": "Offline", "active": active,
        "profile": {"id": id, "name": nickname, "skin": {"id": "", "url": "", "variant": ""}, "capes": []},
        "ygg": {"token": "0", "iat": issued, "extra": {"clientToken": id, "userName": nickname}}
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepares_a_canonical_profile_without_replacing_existing_accounts() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("accounts.json");
        let existing = json!({"type": "MSA", "profile": {"name": "Notch"}, "active": true});
        fs::write(
            &path,
            serde_json::to_vec(&json!({"formatVersion": 3, "accounts": [existing]}))?,
        )?;

        prepare_profile(folder.path(), "Notch")?;
        prepare_profile(folder.path(), "Notch")?;
        let saved: Value = serde_json::from_slice(&fs::read(path)?)?;
        let accounts = saved["accounts"].as_array().unwrap();
        assert_eq!(accounts.len(), 2);
        assert_eq!(accounts[0]["type"], "Offline");
        assert_eq!(
            accounts[0]["profile"]["id"],
            "b50ad385829d3141a2167e7d7539ba7f"
        );
        assert_eq!(accounts[1], existing);
        Ok(())
    }
}
