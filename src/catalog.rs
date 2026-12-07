use std::collections::HashSet;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Deserialize, Serialize)]
pub struct Catalog {
    pub launcher_url: Option<UrlValue>,
    pub servers: Vec<Server>,
}

#[derive(Deserialize, Serialize)]
pub struct Server {
    pub id: String,
    pub name: String,
    pub subtitle: Option<String>,
    pub description: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub featured_mods: Vec<String>,
    #[serde(default)]
    pub allow_offline: bool,
    pub address: Option<String>,
    pub minecraft_version: Option<String>,
    pub modpack: Option<Modpack>,
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
pub enum Modpack {
    Archive(ArchivePack),
    GitHub(GitHubPack),
}

#[derive(Deserialize, Serialize)]
pub struct ArchivePack {
    pub version: String,
    pub url: UrlValue,
    pub sha256: String,
}

#[derive(Deserialize, Serialize)]
pub struct GitHubPack {
    pub repository: String,
    pub branch: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct UrlValue(Url);

impl TryFrom<String> for UrlValue {
    type Error = anyhow::Error;

    fn try_from(value: String) -> Result<Self> {
        let url = Url::parse(&value).context("URL inválida")?;
        ensure!(
            url.scheme() == "https"
                && url.username().is_empty()
                && url.password().is_none()
                && url.port().is_none()
                && url.fragment().is_none(),
            "Use uma URL HTTPS sem credenciais, porta personalizada ou fragmento"
        );
        Ok(Self(url))
    }
}

impl From<UrlValue> for String {
    fn from(value: UrlValue) -> Self {
        value.0.into()
    }
}

impl UrlValue {
    pub fn as_url(&self) -> &Url {
        &self.0
    }
}

impl Catalog {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let catalog: Self = serde_json::from_slice(data).context("Catálogo inválido")?;
        ensure!(
            !catalog.servers.is_empty(),
            "O catálogo precisa de um servidor"
        );
        let mut ids = HashSet::new();
        for server in &catalog.servers {
            server
                .validate()
                .with_context(|| format!("Servidor {}", server.id))?;
            ensure!(ids.insert(&server.id), "ID duplicado: {}", server.id);
        }
        Ok(catalog)
    }

    pub fn bundled() -> Result<Self> {
        Self::parse(include_bytes!("../config/servers.json"))
    }
}

impl Server {
    fn validate(&self) -> Result<()> {
        ensure!(
            (1..=48).contains(&self.id.len())
                && self
                    .id
                    .bytes()
                    .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == b'-')
                && !self.id.starts_with('-'),
            "O ID deve começar com letra minúscula ou dígito e conter até 48 letras, dígitos ou hífens"
        );
        ensure!(!self.name.trim().is_empty(), "Nome vazio");
        if let Some(address) = &self.address {
            let parsed = Url::parse(&format!("http://{address}"));
            ensure!(
                !address.contains(['/', '\\', '?', '#', '@'])
                    && !address.chars().any(char::is_whitespace)
                    && !address.ends_with(':')
                    && parsed.is_ok_and(|url| url.host().is_some() && url.port() != Some(0)),
                "Endereço Minecraft inválido. Use domínio ou IP com porta opcional"
            );
        }
        if let Some(Modpack::GitHub(pack)) = &self.modpack {
            let identifier = |part: &str| {
                !part.is_empty()
                    && part != "."
                    && part != ".."
                    && part
                        .bytes()
                        .all(|ch| ch.is_ascii_alphanumeric() || b"-_.".contains(&ch))
            };
            ensure!(
                pack.repository
                    .split_once('/')
                    .is_some_and(|(owner, repo)| identifier(owner) && identifier(repo)),
                "Informe o repositório público no formato usuário/repositório"
            );
            ensure!(
                pack.branch.split('/').all(identifier),
                "Branch do modpack inválida"
            );
            ensure!(
                self.minecraft_version.as_deref().is_some_and(identifier),
                "Informe a versão do Minecraft para o modpack GitHub"
            );
        }
        if let Some(Modpack::Archive(pack)) = &self.modpack {
            ensure!(!pack.version.trim().is_empty(), "Versão do modpack vazia");
            let url = pack.url.as_url();
            let direct_download = match url.host_str() {
                Some("raw.githubusercontent.com") => true,
                Some("github.com") => {
                    let segments: Vec<_> = url.path_segments().into_iter().flatten().collect();
                    matches!(
                        segments.as_slice(),
                        [_, _, "releases", "download", _, _]
                            | [_, _, "releases", "latest", "download", _]
                    )
                }
                _ => false,
            };
            ensure!(
                direct_download && url.path().ends_with(".zip") && url.query().is_none(),
                "Informe o link HTTPS direto de um ZIP no GitHub"
            );
            ensure!(
                pack.sha256.len() == 64
                    && pack
                        .sha256
                        .bytes()
                        .all(|ch| ch.is_ascii_digit() || (b'a'..=b'f').contains(&ch)),
                "SHA-256 deve conter 64 caracteres hexadecimais minúsculos"
            );
        }
        Ok(())
    }
}
