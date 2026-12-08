use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::Mutex;

use crate::App;

const SESSION_LIMIT: usize = 1024;
const SESSION_TTL: Duration = Duration::from_secs(1800);
const WAITING_TTL: Duration = Duration::from_secs(90);

#[derive(Default)]
pub struct WebsiteProgress(Mutex<HashMap<String, (Instant, Update)>>);

#[derive(Deserialize, Serialize)]
pub(crate) struct Snapshot<S> {
    pub(crate) stage: S,
    pub(crate) received: u64,
    pub(crate) total: u64,
    pub(crate) finished_files: usize,
    pub(crate) total_files: usize,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Stage {
    Waiting,
    Check,
    LauncherDownload,
    LauncherInstall,
    Download,
    Install,
    JavaDownload,
    JavaInstall,
    GamePrepare,
    GameDownload,
    Launch,
    Ready,
    ReadySingleplayer,
    Error,
    PrismRequired,
    ProfileBusy,
    PackUnavailable,
}

impl Stage {
    fn terminal(self) -> bool {
        matches!(
            self,
            Self::Ready
                | Self::ReadySingleplayer
                | Self::Error
                | Self::PrismRequired
                | Self::ProfileBusy
                | Self::PackUnavailable
        )
    }
}

type Update = Snapshot<Stage>;

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/website-progress", get(read).post(reserve).put(update))
        .route("/api/website-progress/claim", axum::routing::post(claim))
        .layer(DefaultBodyLimit::max(512))
}

fn valid_token(token: &str) -> bool {
    token.len() == 64
        && token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .filter(|token| valid_token(token))
}

fn current(updated: Instant, stage: Stage) -> bool {
    updated.elapsed()
        < if stage == Stage::Waiting {
            WAITING_TTL
        } else {
            SESSION_TTL
        }
}

fn initial(stage: Stage) -> Update {
    Update {
        stage,
        received: 0,
        total: 0,
        finished_files: 0,
        total_files: 0,
    }
}

async fn reserve(State(state): State<Arc<App>>, headers: HeaderMap) -> StatusCode {
    let Some(token) = bearer(&headers) else {
        return StatusCode::FORBIDDEN;
    };
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| url::Url::parse(value).ok());
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok());
    if headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value != "same-origin")
        || origin.is_none_or(|url| {
            Some(&url[url::Position::BeforeHost..url::Position::AfterPort]) != host
        })
    {
        return StatusCode::FORBIDDEN;
    }
    let mut sessions = state.website_progress.0.lock().await;
    sessions.retain(|_, (updated, snapshot)| current(*updated, snapshot.stage));
    if sessions.contains_key(token) {
        return StatusCode::CONFLICT;
    }
    if sessions.len() >= SESSION_LIMIT {
        return StatusCode::SERVICE_UNAVAILABLE;
    }
    sessions.insert(token.to_owned(), (Instant::now(), initial(Stage::Waiting)));
    StatusCode::NO_CONTENT
}

async fn claim(State(state): State<Arc<App>>, headers: HeaderMap) -> StatusCode {
    let Some(token) = bearer(&headers).filter(|_| !headers.contains_key(header::ORIGIN)) else {
        return StatusCode::FORBIDDEN;
    };
    let mut sessions = state.website_progress.0.lock().await;
    match sessions.get_mut(token) {
        Some((time, snapshot))
            if current(*time, snapshot.stage) && snapshot.stage == Stage::Waiting =>
        {
            *time = Instant::now();
            *snapshot = initial(Stage::Check);
            StatusCode::NO_CONTENT
        }
        Some((time, snapshot)) if current(*time, snapshot.stage) => StatusCode::CONFLICT,
        _ => StatusCode::NOT_FOUND,
    }
}

async fn read(State(state): State<Arc<App>>, headers: HeaderMap) -> Response {
    let Some(token) = bearer(&headers) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let sessions = state.website_progress.0.lock().await;
    match sessions.get(token) {
        Some((updated, snapshot))
            if current(*updated, snapshot.stage) && snapshot.stage != Stage::Waiting =>
        {
            Json(snapshot).into_response()
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn update(
    State(state): State<Arc<App>>,
    headers: HeaderMap,
    Json(snapshot): Json<Update>,
) -> StatusCode {
    let Some(token) = bearer(&headers) else {
        return StatusCode::FORBIDDEN;
    };
    if headers.contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN;
    }
    if snapshot.stage == Stage::Waiting
        || snapshot.received > snapshot.total && snapshot.total != 0
        || snapshot.finished_files > snapshot.total_files
    {
        return StatusCode::UNPROCESSABLE_ENTITY;
    }
    let mut sessions = state.website_progress.0.lock().await;
    match sessions.get_mut(token) {
        Some((time, last)) if last.stage != Stage::Waiting && current(*time, last.stage) => {
            if !last.stage.terminal() {
                *time = Instant::now();
                *last = snapshot;
            }
            StatusCode::NO_CONTENT
        }
        _ => StatusCode::NOT_FOUND,
    }
}

#[cfg(windows)]
mod windows {
    use std::{env, fs, io, path::PathBuf};

    use anyhow::{Context, Result, bail, ensure};
    use reqwest::{Client, redirect};
    use sha2::{Digest, Sha256};
    use tokio::sync::watch;
    use url::Url;
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};

    use super::{Duration, Snapshot, Stage, valid_token};
    use crate::{AccountMode, Catalog, PlayOptions, Progress, freesm, launcher, start_game};

    const DEFAULT_SITE: &str = "http://panel.redetotalcraft.com:25572/";
    const DEFAULT_CATALOG: &str =
        "https://raw.githubusercontent.com/GilbertoKPL/TotalConector/main/config/servers.json";

    fn configured_catalog() -> Result<Option<Url>> {
        let value = env::var("TOTALCONECTOR_CATALOG_URL")
            .ok()
            .or(option_env!("TOTALCONECTOR_CATALOG_URL").map(str::to_owned))
            .filter(|value| !value.is_empty());
        value
            .map(|value| {
                let url = Url::parse(&value).context("URL do catálogo inválida")?;
                let trusted_transport = url.scheme() == "https"
                    || (url.scheme() == "http"
                        && url
                            .host_str()
                            .is_some_and(|host| matches!(host, "127.0.0.1" | "localhost")));
                ensure!(
                    trusted_transport
                        && url.host().is_some()
                        && url.username().is_empty()
                        && url.password().is_none()
                        && url.query().is_none()
                        && url.fragment().is_none()
                        && url.path() == "/api/catalog",
                    "Configure TOTALCONECTOR_CATALOG_URL com https://seu-site/api/catalog."
                );
                Ok(url)
            })
            .transpose()
    }

    fn website(catalog: Option<&Url>) -> Result<Url> {
        match catalog {
            Some(catalog) => Ok(catalog.join("/")?),
            None => Ok(Url::parse(DEFAULT_SITE)?),
        }
    }

    pub fn install_and_open() -> Result<()> {
        let page = website(configured_catalog()?.as_ref())?;
        let binary = install_binary()?;
        let registry = RegKey::predef(HKEY_CURRENT_USER);
        let (protocol, _) = registry.create_subkey(r"Software\Classes\totalconector")?;
        protocol.set_value("", &"URL:TotalConector")?;
        let (command, _) = protocol.create_subkey(r"shell\open\command")?;
        command.set_value(
            "",
            &format!("\"{}\" --activate-web \"%1\"", binary.display()),
        )?;
        protocol.set_value("URL Protocol", &"")?;
        println!("Integração ativada. Abra {page}");
        if env::var_os("TOTALCONECTOR_NO_BROWSER").is_none() {
            open::that_detached(page.as_str()).context("Não foi possível abrir o catálogo")?;
        }
        Ok(())
    }

    fn install_binary() -> Result<PathBuf> {
        let source = env::current_exe()?;
        let mut file = fs::File::open(&source)?;
        let mut hasher = Sha256::new();
        io::copy(&mut file, &mut hasher)?;
        let hash = format!("{:x}", hasher.finalize());
        let base = PathBuf::from(
            env::var_os("LOCALAPPDATA").context("Pasta de dados do Windows indisponível")?,
        );
        let root = base.join("TotalConector").join("App").join(&hash[..16]);
        fs::create_dir_all(&root)?;
        let binary = root.join("TotalConector.exe");
        if !binary.is_file() {
            let mut staging = tempfile::NamedTempFile::new_in(&root)?;
            io::copy(&mut fs::File::open(source)?, &mut staging)?;
            match staging.persist_noclobber(&binary) {
                Ok(_) => (),
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => (),
                Err(error) => return Err(error).context("Falha ao instalar o TotalConector"),
            }
        }
        Ok(binary)
    }

    struct Activation {
        token: String,
        server: String,
        options: PlayOptions,
    }

    fn parse_link(raw: &str, site: &Url) -> Result<Activation> {
        ensure!(raw.len() <= 512, "Link do launcher inválido.");
        let url = Url::parse(raw).context("Link do launcher inválido")?;
        ensure!(
            url.scheme() == "totalconector"
                && url.host_str() == Some("play")
                && url.path() == "/v1"
                && url.username().is_empty()
                && url.password().is_none()
                && url.port().is_none()
                && url.fragment().is_none(),
            "Link do launcher inválido."
        );
        let (mut token, mut server, mut mode, mut nickname, mut solo, mut origin) =
            (None, None, None, None, None, None);
        for (key, value) in url.query_pairs() {
            let field = match key.as_ref() {
                "ticket" => &mut token,
                "server" => &mut server,
                "mode" => &mut mode,
                "nickname" => &mut nickname,
                "singleplayer" => &mut solo,
                "site" => &mut origin,
                _ => bail!("Parâmetro desconhecido no link do launcher."),
            };
            ensure!(
                field.replace(value.into_owned()).is_none(),
                "Parâmetro duplicado no link do launcher."
            );
        }
        ensure!(
            origin.as_deref() == Some(&site.origin().ascii_serialization()),
            "Abra o catálogo configurado no TotalConector."
        );
        let token = token
            .filter(|token| valid_token(token))
            .context("Código da sessão inválido")?;
        let server = server
            .filter(|id| {
                !id.is_empty()
                    && id.len() <= 64
                    && id
                        .bytes()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-' || ch == b'_')
            })
            .context("Servidor inválido")?;
        let mode = match mode.as_deref() {
            Some("offline") => AccountMode::Offline,
            Some("microsoft") => AccountMode::Microsoft,
            _ => bail!("Tipo de conta inválido."),
        };
        let nickname = match mode {
            AccountMode::Offline => Some(
                nickname
                    .filter(|value| freesm::valid_nickname(value))
                    .context("Nick inválido")?,
            ),
            AccountMode::Microsoft => None,
        };
        let singleplayer = match solo.as_deref() {
            Some("true") => true,
            Some("false") => false,
            _ => bail!("Modo de jogo inválido."),
        };
        Ok(Activation {
            token,
            server,
            options: PlayOptions {
                mode,
                singleplayer,
                nickname,
            },
        })
    }

    pub async fn activate(raw: &str) -> Result<()> {
        let catalog_url = configured_catalog()?;
        let site = website(catalog_url.as_ref())?;
        let Activation {
            token,
            server,
            options,
        } = parse_link(raw, &site)?;
        let endpoint = site.join("api/website-progress")?;
        let relay = Client::builder()
            .redirect(redirect::Policy::none())
            .timeout(Duration::from_secs(3))
            .build()?;
        let claim = site.join("api/website-progress/claim")?;
        let mut accepted = false;
        for _ in 0..12 {
            match relay.post(claim.clone()).bearer_auth(&token).send().await {
                Ok(response) if response.status() == reqwest::StatusCode::NO_CONTENT => {
                    accepted = true;
                    break;
                }
                Ok(response) if response.status() != reqwest::StatusCode::NOT_FOUND => break,
                _ => tokio::time::sleep(Duration::from_millis(400)).await,
            }
        }
        ensure!(accepted, "Não foi possível confirmar o pedido com o site.");
        let game_client = launcher::http_client()?;
        let (progress, mut updates) = watch::channel(Progress::default());
        Progress::stage(&progress, "check");

        let report = tokio::spawn({
            let relay = relay.clone();
            let endpoint = endpoint.clone();
            let token = token.clone();
            async move {
                let mut tick = tokio::time::interval(Duration::from_millis(900));
                let mut last = Vec::new();
                loop {
                    tick.tick().await;
                    let value = updates.borrow_and_update().clone();
                    let body = serde_json::to_vec(&value.for_website()).unwrap();
                    if body != last
                        && report_progress(&relay, &endpoint, &token, body.clone())
                            .await
                            .is_ok()
                    {
                        last = body;
                    }
                }
            }
        });

        let result = async {
            let source = catalog_url.unwrap_or_else(|| Url::parse(DEFAULT_CATALOG).unwrap());
            let catalog_client = if source.scheme() == "http" {
                &relay
            } else {
                &game_client
            };
            let catalog = match launcher::fetch_catalog(catalog_client, &source).await {
                Ok(catalog) => catalog,
                Err(_) => Catalog::bundled().map_err(|_| Stage::Error)?,
            };
            let server = catalog
                .servers
                .iter()
                .find(|entry| entry.id == server)
                .ok_or(Stage::Error)?;
            let offline = matches!(options.mode, AccountMode::Offline);
            if offline && !server.allow_offline
                || server.modpack.is_none()
                || !options.singleplayer && server.address.is_none()
            {
                return Err(Stage::Error);
            }
            let executable = options.mode.find_launcher();
            if executable.is_none() && !offline {
                return Err(Stage::PrismRequired);
            }
            start_game(&game_client, server, &options, executable, &progress)
                .await
                .map_err(|error| {
                    eprintln!("TotalConector: {error:#}");
                    if error.to_string().starts_with("O Freesm já está em uso") {
                        Stage::ProfileBusy
                    } else if error.chain().any(|cause| {
                        cause
                            .downcast_ref::<reqwest::Error>()
                            .is_some_and(|failure| {
                                failure
                                    .url()
                                    .is_some_and(|url| url.host_str() == Some("api.github.com"))
                                    && matches!(
                                        failure.status(),
                                        Some(
                                            reqwest::StatusCode::FORBIDDEN
                                                | reqwest::StatusCode::TOO_MANY_REQUESTS
                                        )
                                    )
                            })
                    }) {
                        Stage::PackUnavailable
                    } else {
                        Stage::Error
                    }
                })
        }
        .await;
        report.abort();
        let _ = report.await;
        let stage = match result {
            Ok(_) if options.singleplayer => Stage::ReadySingleplayer,
            Ok(_) => Stage::Ready,
            Err(stage) => stage,
        };
        let body = serde_json::to_vec(&Snapshot {
            stage,
            received: 0,
            total: 0,
            finished_files: 0,
            total_files: 0,
        })?;
        for _ in 0..3 {
            if report_progress(&relay, &endpoint, &token, body.clone())
                .await
                .is_ok()
            {
                break;
            }
        }
        if let Ok(game) = result {
            let _ = game.join();
        }
        Ok(())
    }

    async fn report_progress(
        client: &Client,
        endpoint: &Url,
        token: &str,
        bytes: Vec<u8>,
    ) -> Result<()> {
        let response = client
            .put(endpoint.clone())
            .bearer_auth(token)
            .header("Content-Type", "application/json")
            .body(bytes)
            .send()
            .await?;
        ensure!(
            response.status() == reqwest::StatusCode::NO_CONTENT,
            "O site recusou o progresso"
        );
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn validates_window_activation() -> Result<()> {
            let site = Url::parse(DEFAULT_SITE)?;
            let token = "a".repeat(64);
            let valid = format!(
                "totalconector://play/v1?ticket={token}&server=totalcraft-v1&mode=offline&nickname=Jogador_1&singleplayer=true&site=http%3A%2F%2Fpanel.redetotalcraft.com%3A25572"
            );
            let activation = parse_link(&valid, &site)?;
            assert_eq!(activation.server, "totalcraft-v1");
            assert_eq!(activation.options.nickname.as_deref(), Some("Jogador_1"));
            assert!(activation.options.singleplayer);
            assert!(parse_link(&format!("{valid}&server=other"), &site).is_err());
            assert!(parse_link(&valid.replace("Jogador_1", "foo%20bar"), &site).is_err());
            assert!(
                parse_link(
                    &valid.replace("panel.redetotalcraft.com", "example.com"),
                    &site
                )
                .is_err()
            );
            Ok(())
        }
    }
}

#[cfg(windows)]
pub use windows::{activate, install_and_open};
