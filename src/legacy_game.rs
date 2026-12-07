use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use futures_util::{TryStreamExt, stream};
use serde::Deserialize;
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use sha2::Sha256;

use crate::progress::{Progress, ProgressSender};

const LWJGL: &str = "2.9.4-nightly-20150209";
const METADATA: [(&str, &str, &str, u64); 2] = [
    (
        "net.minecraft",
        "1.5.2",
        "1dcf3bbef59e7aec6528c9cd6ae270cbd0451d6ba3a840c6f77c9435749a684f",
        1268,
    ),
    (
        "org.lwjgl",
        LWJGL,
        "5634417c603e9f1b91c59cc2a5a8676831f7a95a7da59ca682c0f8014e95c813",
        7528,
    ),
];
const LIBRARIES: [(&str, &str, u64); 7] = [
    (
        "net/java/jinput/jinput-platform/2.0.5/jinput-platform-2.0.5-natives-windows.jar",
        "385ee093e01f587f30ee1c8a2ee7d408fd732e16",
        155179,
    ),
    (
        "net/java/jinput/jinput/2.0.5/jinput-2.0.5.jar",
        "39c7796b469a600f72380316f6b1f11db6c2c7c4",
        208338,
    ),
    (
        "net/java/jutils/jutils/1.0.0/jutils-1.0.0.jar",
        "e12fe1fda814bd348c1579329c86943d2cd3c6a6",
        7508,
    ),
    (
        "org/lwjgl/lwjgl/lwjgl-platform/2.9.4-nightly-20150209/lwjgl-platform-2.9.4-nightly-20150209.jar",
        "b04f3ee8f5e43fa3b162981b50bb72fe1acabb33",
        22,
    ),
    (
        "org/lwjgl/lwjgl/lwjgl-platform/2.9.4-nightly-20150209/lwjgl-platform-2.9.4-nightly-20150209-natives-windows.jar",
        "b84d5102b9dbfabfeb5e43c7e2828d98a7fc80e0",
        613748,
    ),
    (
        "org/lwjgl/lwjgl/lwjgl/2.9.4-nightly-20150209/lwjgl-2.9.4-nightly-20150209.jar",
        "697517568c68e78ae0b4544145af031c81082dfe",
        1047168,
    ),
    (
        "org/lwjgl/lwjgl/lwjgl_util/2.9.4-nightly-20150209/lwjgl_util-2.9.4-nightly-20150209.jar",
        "d51a7c040a721d13efdfbd34f8b257b2df882ad0",
        173887,
    ),
];

struct GameFile {
    target: PathBuf,
    url: String,
    hash: String,
    size: u64,
}

#[derive(Deserialize)]
struct AssetIndex {
    objects: HashMap<String, Asset>,
}

#[derive(Deserialize)]
struct Asset {
    hash: String,
    size: u64,
}

pub async fn prepare(
    client: &reqwest::Client,
    root: &Path,
    instance: &str,
    progress: &ProgressSender,
) -> Result<()> {
    Progress::stage(progress, "game_prepare");
    let instance_dir = root.join("instances").join(instance);
    for (uid, version, hash, size) in METADATA {
        let target = instance_dir.join("patches").join(format!("{uid}.json"));
        if !target.is_file() {
            let file = GameFile {
                target,
                url: format!("https://meta.freesmlauncher.org/v1/{uid}/{version}.json"),
                hash: hash.into(),
                size,
            };
            fetch_file(client, &file, None).await?;
        }
    }
    let profile_path = instance_dir.join("mmc-pack.json");
    let mut profile: Value = serde_json::from_slice(&fs::read(&profile_path)?)?;
    let components = profile["components"]
        .as_array_mut()
        .context("Componentes do Minecraft inválidos")?;
    if !components
        .iter()
        .any(|component| component["uid"] == "org.lwjgl")
    {
        components.insert(
            0,
            json!({"uid": "org.lwjgl", "version": LWJGL, "dependencyOnly": true}),
        );
        write_file(&profile_path, &serde_json::to_vec_pretty(&profile)?)?;
    }

    let index_hash = "3d8e55480977e32acd9844e545177e69a52f594b";
    let index = GameFile {
        target: root.join("assets/indexes/pre-1.6.json"),
        url: format!("https://piston-meta.mojang.com/v1/packages/{index_hash}/pre-1.6.json"),
        hash: index_hash.into(),
        size: 74091,
    };
    let valid_index = fs::read(&index.target)
        .is_ok_and(|bytes| format!("{:x}", Sha1::digest(&bytes)) == index_hash);
    if !valid_index {
        fetch_file(client, &index, None).await?;
    }
    let index_bytes = fs::read(&index.target)?;
    let assets: AssetIndex = serde_json::from_slice(&index_bytes)?;
    let client_hash = "465378c9dc2f779ae1d6e8046ebc46fb53a57968";
    let mut missing = vec![GameFile {
        target: root.join("libraries/com/mojang/minecraft/1.5.2/minecraft-1.5.2-client.jar"),
        url: format!("https://piston-data.mojang.com/v1/objects/{client_hash}/client.jar"),
        hash: client_hash.into(),
        size: 5564661,
    }];
    missing.extend(LIBRARIES.into_iter().map(|(path, hash, size)| GameFile {
        target: root.join("libraries").join(path),
        url: format!("https://libraries.minecraft.net/{path}"),
        hash: hash.into(),
        size,
    }));
    let mut seen = std::collections::HashSet::new();
    for asset in assets.objects.into_values() {
        ensure!(
            asset.hash.len() == 40 && asset.hash.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "Hash de asset inválido"
        );
        if !seen.insert(asset.hash.clone()) {
            continue;
        }
        let object = format!("{}/{}", &asset.hash[..2], asset.hash);
        missing.push(GameFile {
            target: root.join("assets/objects").join(&object),
            url: format!("https://resources.download.minecraft.net/{object}"),
            hash: asset.hash,
            size: asset.size,
        });
    }
    missing.retain(|file| !complete(file));
    if missing.is_empty() {
        return Ok(());
    }
    Progress::transfer(
        progress,
        "game_download",
        missing.iter().map(|file| file.size).sum(),
        missing.len(),
    );
    stream::iter(missing.iter().map(Ok::<_, anyhow::Error>))
        .try_for_each_concurrent(12, |file| fetch_file(client, file, Some(progress)))
        .await
}

fn complete(file: &GameFile) -> bool {
    fs::metadata(&file.target)
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() == file.size)
}

async fn fetch_file(
    client: &reqwest::Client,
    file: &GameFile,
    progress: Option<&ProgressSender>,
) -> Result<()> {
    let name = file.target.file_name().unwrap().to_string_lossy();
    let mut result = client
        .get(&file.url)
        .send()
        .await
        .with_context(|| format!("Falha ao baixar {name}"))?
        .error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = result.chunk().await? {
        ensure!(
            bytes.len() as u64 + chunk.len() as u64 <= file.size,
            "Tamanho inválido para {name}"
        );
        bytes.extend_from_slice(&chunk);
        if let Some(progress) = progress {
            Progress::received(progress, chunk.len(), &name);
        }
    }
    let hash = if file.hash.len() == 40 {
        format!("{:x}", Sha1::digest(&bytes))
    } else {
        format!("{:x}", Sha256::digest(&bytes))
    };
    ensure!(
        bytes.len() as u64 == file.size && hash == file.hash,
        "Verificação falhou para {name}"
    );
    write_file(&file.target, &bytes)?;
    if let Some(progress) = progress {
        Progress::file_finished(progress);
    }
    Ok(())
}

fn write_file(target: &Path, bytes: &[u8]) -> Result<()> {
    let parent = target.parent().unwrap();
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.persist(target)
        .with_context(|| format!("Falha ao gravar {}", target.display()))?;
    Ok(())
}
