use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use futures_util::{TryStreamExt, stream};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use tokio::io::AsyncWriteExt;
use url::Url;

use crate::{
    catalog::{GitHubPack, Server},
    progress::{Progress, ProgressSender},
};

const TECHNIC_JAR: &str = "jarmods/totalcraft-technic.jar";
const PATCH: &str = "patches/custom.jarmod.totalcraft-technic.json";
const EMBEDDED_FORGE_MINECRAFT: &str = "1.5.2";

struct Endpoints {
    api: Url,
    raw: Url,
}

#[derive(Deserialize)]
struct GitRef {
    object: GitObject,
}

#[derive(Deserialize)]
struct GitObject {
    sha: String,
}

#[derive(Clone, Serialize)]
pub struct Update {
    sha: String,
    title: String,
    date: String,
    description: String,
}

#[derive(Deserialize)]
struct Commit {
    sha: String,
    commit: CommitDetails,
    parents: Vec<GitObject>,
}

#[derive(Deserialize)]
struct CommitDetails {
    message: String,
    committer: CommitDate,
}

#[derive(Deserialize)]
struct CommitDate {
    date: String,
}

pub async fn updates(client: &Client, pack: &GitHubPack) -> Result<Vec<Update>> {
    let base = Url::parse("https://api.github.com/")?;
    let api = url(
        &base,
        ["repos"].into_iter().chain(pack.repository.split('/')),
    );
    let mut request = url(&api, ["commits"]);
    request
        .query_pairs_mut()
        .append_pair("sha", &pack.branch)
        .append_pair("per_page", "3");
    let commits: Vec<Commit> = github_json(client, request).await?;
    let mut inventories = BTreeMap::new();
    let mut updates = Vec::new();
    for entry in commits {
        validate_sha(&entry.sha)?;
        let (title, body) = entry
            .commit
            .message
            .trim()
            .split_once('\n')
            .unwrap_or((&entry.commit.message, ""));
        let description = if body.trim().is_empty() {
            summarize_commit(client, &api, &entry, &mut inventories)
                .await
                .unwrap_or_default()
        } else {
            body.trim().to_owned()
        };
        updates.push(Update {
            sha: entry.sha,
            title: title.trim().to_owned(),
            date: entry.commit.committer.date,
            description,
        });
    }
    Ok(updates)
}

#[derive(Deserialize)]
struct Tree {
    truncated: bool,
    tree: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    path: String,
    mode: String,
    sha: String,
    size: Option<u64>,
}

struct FileEntry {
    remote: String,
    local: String,
    sha: String,
    size: u64,
}

type FileHashes = BTreeMap<String, String>;

async fn fetch_tree(client: &Client, api: &Url, commit: &str) -> Result<Tree> {
    validate_sha(commit)?;
    let mut request = url(api, ["git", "trees", commit]);
    request.query_pairs_mut().append_pair("recursive", "1");
    let tree: Tree = github_json(client, request).await?;
    ensure!(
        !tree.truncated,
        "O GitHub retornou uma lista incompleta de arquivos"
    );
    Ok(tree)
}

async fn summarize_commit(
    client: &Client,
    api: &Url,
    entry: &Commit,
    inventories: &mut BTreeMap<String, FileHashes>,
) -> Result<String> {
    let parent = entry.parents.first();
    for sha in std::iter::once(&entry.sha).chain(parent.map(|commit| &commit.sha)) {
        if !inventories.contains_key(sha) {
            let tree = fetch_tree(client, api, sha).await?;
            let files = tree
                .tree
                .into_iter()
                .filter(|item| item.mode != "040000")
                .map(|item| (item.path, format!("{}:{}", item.mode, item.sha)))
                .collect();
            inventories.insert(sha.to_owned(), files);
        }
    }
    let empty = FileHashes::new();
    let before = parent.map_or(&empty, |commit| &inventories[&commit.sha]);
    Ok(describe_changes(before, &inventories[&entry.sha]))
}

fn describe_changes(before: &FileHashes, after: &FileHashes) -> String {
    let added: Vec<_> = after
        .keys()
        .filter(|path| !before.contains_key(*path))
        .collect();
    let changed: Vec<_> = after
        .iter()
        .filter_map(|(path, sha)| before.get(path).filter(|old| *old != sha).map(|_| path))
        .collect();
    let removed: Vec<_> = before
        .keys()
        .filter(|path| !after.contains_key(*path))
        .collect();
    let edits = [
        (&added, "novo", "Adicionou"),
        (&changed, "alterado", "Alterou"),
        (&removed, "removido", "Removeu"),
    ];
    let count = added.len() + changed.len() + removed.len();
    if count == 1
        && let Some((paths, _, verb)) = edits.iter().find(|(paths, _, _)| !paths.is_empty())
    {
        return format!("{verb} {}.", paths[0]);
    }
    let sizes: Vec<_> = edits
        .iter()
        .filter_map(|(paths, label, _)| match paths.len() {
            0 => None,
            1 => Some(format!("1 arquivo {label}")),
            count => Some(format!("{count} arquivos {label}s")),
        })
        .collect();
    if sizes.is_empty() {
        return String::new();
    }
    let areas: BTreeSet<_> = added
        .into_iter()
        .chain(changed)
        .chain(removed)
        .filter_map(|path| match path.split('/').next()? {
            "mods" | "coremods" => Some("mods"),
            "config" | "defaultconfigs" | "options.txt" | "optionsof.txt" => Some("configurações"),
            "lib" => Some("bibliotecas"),
            "texturepacks" | "resourcepacks" => Some("pacotes de texturas"),
            "bin" => Some("arquivos de instalação"),
            "servers.dat" => Some("lista de servidores"),
            _ => None,
        })
        .collect();
    let mut summary = sizes.join(", ");
    summary.push('.');
    if !areas.is_empty() {
        summary.push_str(" Inclui mudanças em ");
        summary.push_str(&areas.into_iter().collect::<Vec<_>>().join(", "));
        summary.push('.');
    }
    summary
}

pub async fn sync(
    client: &Client,
    root: &Path,
    server: &Server,
    pack: &GitHubPack,
    progress: &ProgressSender,
) -> Result<String> {
    let endpoints = Endpoints {
        api: Url::parse("https://api.github.com/")?,
        raw: Url::parse("https://raw.githubusercontent.com/")?,
    };
    sync_from(client, &endpoints, root, server, pack, progress).await
}

async fn sync_from(
    client: &Client,
    endpoints: &Endpoints,
    root: &Path,
    server: &Server,
    pack: &GitHubPack,
    progress: &ProgressSender,
) -> Result<String> {
    let instance_id = format!("{}-github", server.id);
    let instance = game_path(root, &format!("instances/{instance_id}"))?;
    fs::create_dir_all(&instance).context("Não foi possível criar a pasta da instância")?;
    let monitor = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(game_path(&instance, ".totalconector-lock")?)?;
    monitor
        .try_lock()
        .context("A instância já está sendo atualizada em outro processo")?;

    let index_path = game_path(&instance, ".totalconector-files.json")?;
    let previous: FileHashes = match fs::read(&index_path) {
        Ok(bytes) => serde_json::from_slice(&bytes).context("Índice local do modpack inválido")?,
        Err(error) if error.kind() == ErrorKind::NotFound => BTreeMap::new(),
        Err(error) => return Err(error).context("Falha ao ler o índice local"),
    };
    for path in previous.keys() {
        ensure!(
            path == TECHNIC_JAR || path.starts_with("minecraft/"),
            "Entrada inválida no índice local"
        );
        validate_path(path)?;
    }

    let api = url(
        &endpoints.api,
        ["repos"].into_iter().chain(pack.repository.split('/')),
    );
    let reference: GitRef = github_json(
        client,
        url(
            &api,
            ["git", "refs", "heads"]
                .into_iter()
                .chain(pack.branch.split('/')),
        ),
    )
    .await
    .with_context(|| {
        format!(
            "Falha ao consultar {} na branch {}",
            pack.repository, pack.branch
        )
    })?;
    let commit = &reference.object.sha;
    let tree = fetch_tree(client, &api, commit)
        .await
        .context("Falha ao listar os arquivos do commit")?;
    let (files, hashes) = file_index(tree)?;

    let mut pending = Vec::new();
    for file in &files {
        let target = game_path(&instance, &file.local)?;
        if previous.get(&file.local) != Some(&file.sha) || !target.is_file() {
            pending.push(file);
        }
    }

    let total: u64 = pending.iter().map(|file| file.size).sum();
    let staging = tempfile::Builder::new()
        .prefix(".github-")
        .tempdir_in(root)?;
    if !pending.is_empty() {
        let raw = url(
            &endpoints.raw,
            pack.repository.split('/').chain([commit.as_str()]),
        );
        Progress::downloading(progress, total, pending.len());
        stream::iter(pending.iter().map(Ok::<_, anyhow::Error>))
            .try_for_each_concurrent(6, |file| {
                let file_url = url(&raw, file.remote.split('/'));
                download(
                    client,
                    file_url,
                    staging.path().join(&file.local),
                    file,
                    progress,
                )
            })
            .await?;
    }

    Progress::stage(progress, "install");
    let version = server
        .minecraft_version
        .as_deref()
        .context("Versão do Minecraft ausente")?;
    let staged_jar = staging.path().join(TECHNIC_JAR);
    let update_profile = staged_jar.is_file()
        || !game_path(&instance, "mmc-pack.json")?.is_file()
        || !game_path(&instance, PATCH)?.is_file();
    let forge = if update_profile {
        let jar = if staged_jar.is_file() {
            staged_jar
        } else {
            game_path(&instance, TECHNIC_JAR)?
        };
        Some(
            forge_version(&jar, version)
                .context("O modpack.jar do Technic não corresponde ao perfil Forge")?,
        )
    } else {
        None
    };

    for removed in previous.keys().filter(|path| !hashes.contains_key(*path)) {
        let path = game_path(&instance, removed)?;
        match fs::remove_file(&path) {
            Ok(()) => (),
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
            Err(error) => return Err(error).with_context(|| format!("Falha ao remover {removed}")),
        }
    }
    for file in pending {
        let target = game_path(&instance, &file.local)?;
        fs::create_dir_all(target.parent().unwrap())?;
        if target.is_dir() {
            fs::remove_dir(&target)
                .with_context(|| format!("A pasta {} precisa estar vazia", file.local))?;
        }
        fs::rename(staging.path().join(&file.local), target).with_context(|| {
            format!(
                "Falha ao instalar {}. Feche o jogo e tente novamente",
                file.remote
            )
        })?;
    }
    if let Some(forge) = forge {
        write_profile(&instance, version, &forge)?;
    } else if version == EMBEDDED_FORGE_MINECRAFT {
        migrate_embedded_forge(&instance)?;
    }
    let instance_config = game_path(&instance, "instance.cfg")?;
    if !instance_config.is_file() {
        let name = server.name.replace(['\n', '\r'], " ");
        write_atomic(
            &instance_config,
            format!("InstanceType=OneSix\nname={name}\n").as_bytes(),
        )?;
    }
    write_atomic(&index_path, &serde_json::to_vec(&hashes)?)?;
    Ok(instance_id)
}

fn url<'a>(base: &Url, parts: impl IntoIterator<Item = &'a str>) -> Url {
    let mut result = base.clone();
    result
        .path_segments_mut()
        .unwrap()
        .pop_if_empty()
        .extend(parts);
    result
}

async fn github_json<T: serde::de::DeserializeOwned>(client: &Client, url: Url) -> Result<T> {
    let response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .timeout(std::time::Duration::from_secs(12))
        .send()
        .await?
        .error_for_status()?;
    Ok(serde_json::from_slice(&response.bytes().await?)?)
}

fn file_index(tree: Tree) -> Result<(Vec<FileEntry>, FileHashes)> {
    let mut entries = Vec::new();
    let mut hashes = BTreeMap::new();
    let mut case_insensitive = HashSet::new();
    let mut total = 0u64;
    for entry in tree.tree {
        let path = entry.path.as_str();
        let local = match path.split_once('/') {
            _ if path == "bin/modpack.jar" => TECHNIC_JAR.to_owned(),
            Some((
                "mods" | "coremods" | "config" | "lib" | "texturepacks" | "resourcepacks"
                | "shaderpacks" | "scripts" | "kubejs" | "defaultconfigs",
                _,
            )) => format!("minecraft/{path}"),
            None if matches!(
                path,
                "options.txt" | "optionsof.txt" | "servers.dat" | "liteloader.properties"
            ) =>
            {
                format!("minecraft/{path}")
            }
            _ => continue,
        };
        if entry.mode == "040000" {
            continue;
        }
        ensure!(
            matches!(entry.mode.as_str(), "100644" | "100755"),
            "A entrada {path} não é um arquivo regular"
        );
        validate_path(&local)?;
        validate_sha(&entry.sha)?;
        ensure!(
            case_insensitive.insert(local.to_lowercase()),
            "Dois arquivos ocupam o mesmo caminho no Windows: {path}"
        );
        let size = entry.size.context("Tamanho do arquivo ausente no GitHub")?;
        total = total
            .checked_add(size)
            .context("Tamanho de modpack inválido")?;
        ensure!(total <= 8 * 1024 * 1024 * 1024, "O modpack excede 8 GiB");
        hashes.insert(local.clone(), entry.sha.clone());
        entries.push(FileEntry {
            remote: entry.path,
            local,
            sha: entry.sha,
            size,
        });
    }
    ensure!(
        hashes.contains_key(TECHNIC_JAR),
        "O repositório precisa conter bin/modpack.jar do Technic"
    );
    // Larger transfers can run in parallel while smaller game files finish.
    entries.sort_by_key(|file| std::cmp::Reverse(file.size));
    Ok((entries, hashes))
}

fn validate_sha(sha: &str) -> Result<()> {
    ensure!(
        sha.len() == 40 && sha.bytes().all(|ch| ch.is_ascii_hexdigit()),
        "Hash Git inválido"
    );
    Ok(())
}

fn validate_path(path: &str) -> Result<()> {
    for segment in path.split('/') {
        let stem = segment.split('.').next().unwrap().to_ascii_uppercase();
        let device = matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem[3..].len() == 1
            && stem[3..].bytes().all(|ch| ch.is_ascii_digit());
        ensure!(
            !segment.is_empty()
                && !segment.ends_with(['.', ' '])
                && !device
                && !segment
                    .chars()
                    .any(|ch| ch.is_control() || "\\:*?\"<>|".contains(ch)),
            "Caminho incompatível com o Windows: {path}"
        );
    }
    Ok(())
}

fn game_path(root: &Path, relative: &str) -> Result<PathBuf> {
    let mut path = root.to_path_buf();
    for segment in relative.split('/') {
        path.push(segment);
        match fs::symlink_metadata(&path) {
            Ok(meta) => {
                #[cfg(windows)]
                let indirect = {
                    use std::os::windows::fs::MetadataExt;
                    meta.file_attributes() & 0x400 != 0
                };
                #[cfg(not(windows))]
                let indirect = meta.is_symlink();
                ensure!(!indirect, "Há um link no caminho {}", path.display());
            }
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
            Err(error) => {
                return Err(error).with_context(|| format!("Falha ao verificar {relative}"));
            }
        }
    }
    Ok(path)
}

async fn download(
    client: &Client,
    url: Url,
    target: PathBuf,
    entry: &FileEntry,
    progress: &ProgressSender,
) -> Result<()> {
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .with_context(|| format!("Falha ao baixar {}", entry.remote))?;
    tokio::fs::create_dir_all(target.parent().unwrap()).await?;
    let mut file = tokio::fs::File::create(&target).await?;
    let mut digest = Sha1::new();
    digest.update(format!("blob {}\0", entry.size));
    let mut size = 0u64;
    while let Some(chunk) = response
        .chunk()
        .await
        .with_context(|| format!("Download interrompido: {}", entry.remote))?
    {
        size += chunk.len() as u64;
        ensure!(
            size <= entry.size,
            "Tamanho maior que o publicado: {}",
            entry.remote
        );
        digest.update(&chunk);
        file.write_all(&chunk).await?;
        Progress::received(progress, chunk.len(), &entry.remote);
    }
    file.flush().await?;
    ensure!(
        size == entry.size && format!("{:x}", digest.finalize()) == entry.sha,
        "Arquivo diferente do publicado no commit: {}",
        entry.remote
    );
    Progress::file_finished(progress);
    Ok(())
}

fn forge_version(jar: &Path, minecraft: &str) -> Result<String> {
    let mut zip = zip::ZipArchive::new(File::open(jar)?)?;
    let mut properties = String::new();
    zip.by_name("fmlversion.properties")?
        .take(16 * 1024)
        .read_to_string(&mut properties)?;
    ensure!(
        properties
            .lines()
            .any(|line| line.trim().strip_prefix("fmlbuild.mcversion=") == Some(minecraft)),
        "O JAR precisa corresponder à versão {minecraft} do catálogo"
    );
    properties.clear();
    zip.by_name("forgeversion.properties")?
        .take(16 * 1024)
        .read_to_string(&mut properties)?;
    ["major", "minor", "revision", "build"]
        .into_iter()
        .map(|part| {
            let key = format!("forge.{part}.number=");
            properties
                .lines()
                .find_map(|line| line.trim().strip_prefix(&key))
                .filter(|number| !number.is_empty() && number.bytes().all(|ch| ch.is_ascii_digit()))
                .with_context(|| format!("Versão do Forge sem {key}"))
        })
        .collect::<Result<Vec<_>>>()
        .map(|numbers| numbers.join("."))
}

fn write_profile(instance: &Path, minecraft: &str, forge: &str) -> Result<()> {
    let patch = serde_json::json!({
        "formatVersion": 1,
        "uid": "custom.jarmod.totalcraft-technic",
        "name": "Totalcraft Technic",
        "version": "1",
        "jarMods": [{
            "name": "custom.jarmods:totalcraft-technic:1",
            "MMC-hint": "local",
            "MMC-filename": "totalcraft-technic.jar"
        }]
    });
    let mut components =
        vec![serde_json::json!({"uid": "net.minecraft", "version": minecraft, "important": true})];
    // The 1.5.2 Technic jar carries the complete Forge overlay. A second, signed
    // Forge overlay leaves signatures for the classes the Technic jar replaces.
    if minecraft != EMBEDDED_FORGE_MINECRAFT {
        components.push(serde_json::json!({"uid": "net.minecraftforge", "version": forge}));
    }
    components.push(serde_json::json!({
        "uid": "custom.jarmod.totalcraft-technic",
        "cachedName": format!("Totalcraft Technic (Forge {forge})"),
        "version": "1"
    }));
    let profile = serde_json::json!({"formatVersion": 1, "components": components});
    write_atomic(
        &game_path(instance, PATCH)?,
        &serde_json::to_vec_pretty(&patch)?,
    )?;
    write_atomic(
        &game_path(instance, "mmc-pack.json")?,
        &serde_json::to_vec_pretty(&profile)?,
    )?;
    Ok(())
}

fn migrate_embedded_forge(instance: &Path) -> Result<()> {
    let path = game_path(instance, "mmc-pack.json")?;
    let mut profile: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    let components = profile["components"]
        .as_array_mut()
        .context("Lista de componentes da instância inválida")?;
    let before = components.len();
    components.retain(|component| component["uid"] != "net.minecraftforge");
    if components.len() != before {
        write_atomic(&path, &serde_json::to_vec_pretty(&profile)?)?;
    }
    Ok(())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().unwrap();
    fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.persist(path)
        .with_context(|| format!("Falha ao gravar {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{
        io::Cursor,
        sync::{Arc, Mutex},
    };

    use axum::{
        Json, Router,
        extract::{Request, State},
        http::StatusCode,
        response::IntoResponse,
    };
    use serde_json::json;

    use super::*;
    use crate::catalog::Modpack;

    #[derive(Default)]
    struct MockRepo {
        commit: String,
        files: BTreeMap<String, Vec<u8>>,
        requests: Vec<String>,
        corrupt: bool,
    }

    fn blob_sha(bytes: &[u8]) -> String {
        let mut hash = Sha1::new();
        hash.update(format!("blob {}\0", bytes.len()));
        hash.update(bytes);
        format!("{:x}", hash.finalize())
    }

    async fn github_mock(
        State(repo): State<Arc<Mutex<MockRepo>>>,
        request: Request,
    ) -> axum::response::Response {
        let mut repo = repo.lock().unwrap();
        let path = request.uri().path();
        if path == "/api/repos/example/pack/git/refs/heads/main" {
            return Json(json!({ "object": { "sha": repo.commit } })).into_response();
        }
        if path == format!("/api/repos/example/pack/git/trees/{}", repo.commit) {
            let tree: Vec<_> = repo
                .files
                .iter()
                .map(|(path, bytes)| {
                    json!({
                        "path": path, "mode": "100644", "sha": blob_sha(bytes), "size": bytes.len()
                    })
                })
                .collect();
            return Json(json!({ "truncated": false, "tree": tree })).into_response();
        }
        if let Some(file) = path.strip_prefix(&format!("/raw/example/pack/{}/", repo.commit)) {
            repo.requests.push(file.to_owned());
            if let Some(bytes) = repo.files.get(file) {
                if repo.corrupt && file == "mods/changed.jar" {
                    return vec![0u8; bytes.len()].into_response();
                }
                return bytes.clone().into_response();
            }
        }
        StatusCode::NOT_FOUND.into_response()
    }

    fn technic_jar() -> Result<Vec<u8>> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("fmlversion.properties", options)?;
        zip.write_all(b"fmlbuild.mcversion=1.5.2\n")?;
        zip.start_file("forgeversion.properties", options)?;
        zip.write_all(b"forge.major.number=7\nforge.minor.number=8\nforge.revision.number=1\nforge.build.number=738\n")?;
        Ok(zip.finish()?.into_inner())
    }

    #[test]
    fn commit_summary_counts_changes_and_names_their_areas() {
        let before = BTreeMap::from([
            ("mods/updated.jar".into(), "old".into()),
            ("mods/removed.jar".into(), "old".into()),
        ]);
        let after = BTreeMap::from([
            ("mods/updated.jar".into(), "new".into()),
            ("config/added.cfg".into(), "new".into()),
        ]);
        assert_eq!(
            describe_changes(&before, &after),
            "1 arquivo novo, 1 arquivo alterado, 1 arquivo removido. Inclui mudanças em configurações, mods."
        );
        assert_eq!(describe_changes(&after, &after), "");
        let single = BTreeMap::from([(".gitattributes".into(), "new".into())]);
        assert_eq!(
            describe_changes(&BTreeMap::new(), &single),
            "Adicionou .gitattributes."
        );
    }

    #[tokio::test]
    async fn sync_installs_only_changed_files_and_rejects_a_corrupt_update() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let state = Arc::new(Mutex::new(MockRepo {
            commit: "a".repeat(40),
            files: BTreeMap::from([
                ("bin/minecraft.jar".to_owned(), b"launcher runtime".to_vec()),
                ("bin/modpack.jar".to_owned(), technic_jar()?),
                ("mods/changed.jar".to_owned(), b"old".to_vec()),
                ("mods/removed.jar".to_owned(), b"retired".to_vec()),
                ("options.txt".to_owned(), b"defaults".to_vec()),
            ]),
            ..MockRepo::default()
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let router = Router::new()
            .fallback(github_mock)
            .with_state(state.clone());
        let mock = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let endpoints = Endpoints {
            api: Url::parse(&format!("http://{address}/api/"))?,
            raw: Url::parse(&format!("http://{address}/raw/"))?,
        };
        let server = crate::catalog::Catalog::bundled()?.servers.remove(0);
        assert!(matches!(server.modpack, Some(Modpack::GitHub(_))));
        let pack = GitHubPack {
            repository: "example/pack".into(),
            branch: "main".into(),
        };
        let client = Client::new();
        let progress = tokio::sync::watch::Sender::new(Progress::default());
        let sync_pack = || {
            sync_from(
                &client,
                &endpoints,
                folder.path(),
                &server,
                &pack,
                &progress,
            )
        };

        let instance = folder.path().join("instances").join(sync_pack().await?);
        let game = instance.join("minecraft");
        assert_eq!(state.lock().unwrap().requests.len(), 4);
        assert!(instance.join(TECHNIC_JAR).is_file());
        assert!(!game.join("bin/minecraft.jar").exists());
        assert!(fs::read_to_string(instance.join("mmc-pack.json"))?.contains("7.8.1.738"));
        let profile = instance.join("mmc-pack.json");
        let mut legacy: serde_json::Value = serde_json::from_slice(&fs::read(&profile)?)?;
        legacy["components"].as_array_mut().unwrap().extend([
            json!({"uid": "net.minecraftforge", "version": "7.8.1.738"}),
            json!({"uid": "custom.test", "version": "1"}),
        ]);
        write_atomic(&profile, &serde_json::to_vec(&legacy)?)?;
        state.lock().unwrap().requests.clear();
        sync_pack().await?;
        assert!(state.lock().unwrap().requests.is_empty());
        let migrated = fs::read_to_string(profile)?;
        assert!(!migrated.contains("net.minecraftforge"));
        assert!(migrated.contains("custom.test"));
        fs::write(game.join("options.txt"), "preferências do jogador")?;
        fs::write(game.join("a-personal-file"), "jogador")?;

        {
            let mut repo = state.lock().unwrap();
            repo.commit = "b".repeat(40);
            repo.requests.clear();
            repo.files
                .insert("mods/changed.jar".to_owned(), b"new".to_vec());
            repo.files
                .insert("config/added.cfg".to_owned(), b"config".to_vec());
            repo.files.remove("mods/removed.jar");
            repo.corrupt = true;
        }
        assert!(sync_pack().await.is_err());
        assert_eq!(fs::read(game.join("mods/changed.jar"))?, b"old");
        assert!(game.join("mods/removed.jar").exists());
        assert!(!game.join("config/added.cfg").exists());

        {
            let mut repo = state.lock().unwrap();
            repo.requests.clear();
            repo.corrupt = false;
        }
        sync_pack().await?;
        let mut requests = std::mem::take(&mut state.lock().unwrap().requests);
        requests.sort();
        assert_eq!(requests, ["config/added.cfg", "mods/changed.jar"]);
        assert_eq!(fs::read(game.join("mods/changed.jar"))?, b"new");
        assert!(!game.join("mods/removed.jar").exists());
        assert_eq!(
            fs::read_to_string(game.join("options.txt"))?,
            "preferências do jogador"
        );
        assert!(game.join("a-personal-file").exists());
        sync_pack().await?;
        assert!(state.lock().unwrap().requests.is_empty());
        mock.abort();
        Ok(())
    }
}
