mod browser_game;
mod catalog;
mod freesm;
mod github_pack;
mod launcher;
mod legacy_game;
mod progress;
mod website;

use std::{
    collections::HashMap,
    env,
    net::Ipv4Addr,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use axum::{
    Json, Router,
    extract::{Path, Query, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use tokio::{
    net::TcpListener,
    signal,
    sync::{Mutex, Notify, watch},
};

use catalog::{Catalog, Modpack, UrlValue};
use launcher::AccountMode;
use progress::{Progress, ProgressSender};

struct App {
    catalog: Catalog,
    client: reqwest::Client,
    history: Mutex<HashMap<String, CachedUpdates>>,
    local: Option<Local>,
    website_progress: website::WebsiteProgress,
}

struct CachedUpdates {
    checked: Instant,
    entries: Vec<github_pack::Update>,
}

struct Local {
    host: String,
    origin: String,
    operation: Arc<Mutex<()>>,
    progress: ProgressSender,
    shutdown: Notify,
}

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("TotalConector: {error:#}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let mut catalog = Catalog::bundled()?;
    match args.as_slice() {
        #[cfg(windows)]
        [] => return website::install_and_open(),
        #[cfg(windows)]
        [command, link] if command == "--activate-web" => return website::activate(link).await,
        _ => (),
    }
    let local_mode = match args.as_slice() {
        [] => false,
        [mode] if mode == "--local" => true,
        [mode] if mode == "--web" => false,
        [mode] if mode == "--check" => {
            configure_release(&mut catalog)?;
            return Ok(());
        }
        _ => bail!("Uso: totalconector [--web | --local | --check]"),
    };

    let client = launcher::http_client()?;
    let (listener, local) = if local_mode {
        let catalog_url = env::var("TOTALCONECTOR_CATALOG_URL")
            .ok()
            .or(option_env!("TOTALCONECTOR_CATALOG_URL").map(str::to_owned));
        if let Some(url) = catalog_url.filter(|url| !url.is_empty()) {
            match launcher::remote_catalog(&client, &url).await {
                Ok(remote) => catalog = remote,
                Err(error) => {
                    eprintln!("Catálogo remoto indisponível. Usando o catálogo embutido. {error:#}")
                }
            }
        }
        // Browser worlds are tied to the local HTTP origin, including its port.
        let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, 37781)).await {
            Ok(listener) => listener,
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
                TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?
            }
            Err(error) => return Err(error.into()),
        };
        let host = listener.local_addr()?.to_string();
        let origin = format!("http://{host}");
        let local = Local {
            host,
            origin,
            operation: Arc::new(Mutex::new(())),
            progress: watch::Sender::new(Progress::default()),
            shutdown: Notify::new(),
        };
        (listener, Some(local))
    } else {
        configure_release(&mut catalog)?;
        let port = env::var("SERVER_PORT")
            .or_else(|_| env::var("PORT"))
            .unwrap_or_else(|_| "8080".to_owned())
            .parse::<u16>()
            .context("Porta HTTP inválida")?;
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))
            .await
            .with_context(|| format!("Não foi possível abrir a porta HTTP {port}"))?;
        (listener, None)
    };

    let state = Arc::new(App {
        catalog,
        client,
        history: Mutex::new(HashMap::new()),
        local,
        website_progress: website::WebsiteProgress::default(),
    });
    let mut app = Router::new()
        .route(
            "/",
            get(|| async { Html(include_str!("../web/index.html")) }),
        )
        .route(
            "/app.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/app.css"),
                )
            }),
        )
        .route(
            "/app.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/app.js"),
                )
            }),
        )
        .route(
            "/totalcraft-v1.jpg",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/jpeg")],
                    include_bytes!("../web/totalcraft-v1.jpg").as_slice(),
                )
            }),
        )
        .route("/api/catalog", get(catalog_response))
        .route("/api/updates/{id}", get(updates_response))
        .route(
            "/totalcraft-v1-futuro.jpg",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/jpeg")],
                    include_bytes!("../web/totalcraft-v1-futuro.jpg").as_slice(),
                )
            }),
        )
        .route("/healthz", get(|| async { "ok" }));
    if state.local.is_some() {
        app = app
            .route("/api/play/{id}", post(play))
            .route("/api/progress", get(progress_response))
            .route("/api/exit", post(exit));
    } else {
        app = app.merge(website::routes());
    }
    let app = app
        .with_state(state.clone())
        .merge(browser_game::routes(state.client.clone()))
        .layer(middleware::from_fn(response_headers));

    if let Some(local) = &state.local {
        println!("Abra {} para escolher um servidor.", local.origin);
        if env::var_os("TOTALCONECTOR_NO_BROWSER").is_none()
            && let Err(error) = open::that_detached(&local.origin)
        {
            eprintln!("Abra o endereço acima no navegador. {error}");
        }
    } else {
        println!(
            "TotalConector pronto na porta {}",
            listener.local_addr()?.port()
        );
    }

    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            if let Some(local) = &state.local {
                tokio::select! { _ = shutdown_signal() => {}, _ = local.shutdown.notified() => {} }
            } else {
                shutdown_signal().await;
            }
        })
        .await?;
    Ok(())
}

fn configure_release(catalog: &mut Catalog) -> Result<()> {
    if let Ok(url) = env::var("LAUNCHER_DOWNLOAD_URL")
        && !url.is_empty()
    {
        catalog.launcher_url =
            Some(UrlValue::try_from(url).context("LAUNCHER_DOWNLOAD_URL inválida")?);
    }
    Ok(())
}

async fn response_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers
        .entry(header::CONTENT_SECURITY_POLICY)
        .or_insert_with(|| {
            "default-src 'self'; frame-ancestors 'none'; object-src 'none'; base-uri 'none'"
                .parse()
                .unwrap()
        });
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert_with(|| "no-store".parse().unwrap());
    response
}

#[derive(Serialize)]
struct CatalogResponse<'a> {
    #[serde(flatten)]
    catalog: &'a Catalog,
    mode: &'static str,
}

async fn catalog_response(State(state): State<Arc<App>>) -> Response {
    Json(CatalogResponse {
        catalog: &state.catalog,
        mode: if state.local.is_some() {
            "local"
        } else {
            "web"
        },
    })
    .into_response()
}

async fn updates_response(State(state): State<Arc<App>>, Path(id): Path<String>) -> Response {
    let Some(Modpack::GitHub(pack)) = state
        .catalog
        .servers
        .iter()
        .find(|server| server.id == id)
        .and_then(|server| server.modpack.as_ref())
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut history = state.history.lock().await;
    if let Some(cached) = history.get(&id)
        && cached.checked.elapsed() < Duration::from_secs(300)
    {
        return Json(&cached.entries).into_response();
    }
    match github_pack::updates(&state.client, pack).await {
        Ok(entries) => {
            let response = Json(&entries).into_response();
            history.insert(
                id,
                CachedUpdates {
                    checked: Instant::now(),
                    entries,
                },
            );
            response
        }
        Err(_) => match history.get_mut(&id) {
            Some(cached) => {
                cached.checked = Instant::now();
                Json(&cached.entries).into_response()
            }
            None => StatusCode::BAD_GATEWAY.into_response(),
        },
    }
}

fn local_request<'a>(state: &'a App, headers: &HeaderMap) -> Result<&'a Local, Response> {
    let local = state
        .local
        .as_ref()
        .ok_or_else(|| StatusCode::NOT_FOUND.into_response())?;
    if headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        != Some(&local.host)
        || headers
            .get(header::ORIGIN)
            .and_then(|value| value.to_str().ok())
            != Some(&local.origin)
    {
        return Err(reply(
            StatusCode::FORBIDDEN,
            "Abra esta ação pelo launcher local.",
        ));
    }
    Ok(local)
}

#[derive(Deserialize)]
struct PlayOptions {
    #[serde(default)]
    mode: AccountMode,
    #[serde(default)]
    singleplayer: bool,
    nickname: Option<String>,
}

async fn progress_response(State(state): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Some(local) = &state.local
        && headers
            .get(header::HOST)
            .and_then(|value| value.to_str().ok())
            == Some(&local.host)
    {
        return Json(local.progress.borrow().clone()).into_response();
    }
    StatusCode::FORBIDDEN.into_response()
}

async fn play(
    State(state): State<Arc<App>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(defaults): Query<PlayOptions>,
    body: Option<Json<PlayOptions>>,
) -> Response {
    let local = match local_request(&state, &headers) {
        Ok(local) => local,
        Err(response) => return response,
    };
    let background = body.is_some();
    let mut options = body.map_or(defaults, |Json(options)| options);
    let Some(server_index) = state
        .catalog
        .servers
        .iter()
        .position(|server| server.id == id)
    else {
        return reply(StatusCode::NOT_FOUND, "Servidor não encontrado.");
    };
    let server = &state.catalog.servers[server_index];
    let mode = options.mode;
    if matches!(mode, AccountMode::Offline) && !server.allow_offline {
        return reply(StatusCode::CONFLICT, "Este servidor exige conta Microsoft.");
    }
    if matches!(mode, AccountMode::Offline) {
        let nickname = options.nickname.take().map(|name| name.trim().to_owned());
        if (background || nickname.is_some())
            && !nickname.as_deref().is_some_and(freesm::valid_nickname)
        {
            return reply(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Use um nick de 3 a 16 caracteres com letras, números ou _.",
            );
        }
        options.nickname = nickname;
    } else {
        options.nickname = None;
    }
    if server.modpack.is_none() {
        return reply(StatusCode::CONFLICT, "O modpack ainda não foi publicado.");
    }
    if !options.singleplayer && server.address.is_none() {
        return reply(
            StatusCode::CONFLICT,
            "O endereço deste servidor ainda não foi publicado.",
        );
    }
    let Ok(operation) = local.operation.clone().try_lock_owned() else {
        return reply(
            StatusCode::CONFLICT,
            "Outro modpack já está sendo preparado.",
        );
    };
    let name = mode.launcher_name();
    let executable = mode.find_launcher();
    if executable.is_none() && !matches!(mode, AccountMode::Offline) {
        return reply(
            StatusCode::PRECONDITION_FAILED,
            &format!("Instale o {name} e clique em Jogar novamente."),
        );
    }
    let progress = local.progress.clone();
    Progress::stage(&progress, "check");
    let job = async move {
        let _operation = operation;
        let server = &state.catalog.servers[server_index];
        let result = start_game(&state.client, server, &options, executable, &progress).await;
        let (ok, message) = match result {
            Ok(_) if options.singleplayer => (
                true,
                format!("{name} aberto. Escolha Singleplayer no menu do Minecraft."),
            ),
            Ok(_) => (true, format!("{name} aberto. Iniciando o Minecraft.")),
            Err(error) => (false, format!("{error:#}")),
        };
        Progress::finished(&progress, ok, message.clone());
        (ok, message)
    };
    if background {
        tokio::spawn(job);
        return reply(StatusCode::ACCEPTED, "Preparando o Minecraft.");
    }
    let (ok, message) = job.await;
    reply(
        if ok {
            StatusCode::OK
        } else {
            StatusCode::INTERNAL_SERVER_ERROR
        },
        &message,
    )
}

async fn start_game(
    client: &reqwest::Client,
    server: &catalog::Server,
    options: &PlayOptions,
    executable: Option<std::path::PathBuf>,
    progress: &ProgressSender,
) -> Result<std::thread::JoinHandle<()>> {
    let root = options.mode.data_dir()?;
    let offline = matches!(options.mode, AccountMode::Offline);
    let profile_lock = if offline {
        Some(freesm::lock_profile(&root)?)
    } else {
        None
    };
    let executable = match executable {
        Some(path) => path,
        None => freesm::executable(client, &root, progress).await?,
    };
    Progress::stage(progress, "check");
    let instance = match server
        .modpack
        .as_ref()
        .context("O modpack ainda não foi publicado")?
    {
        Modpack::GitHub(pack) => github_pack::sync(client, &root, server, pack, progress).await?,
        Modpack::Archive(pack) => {
            launcher::install_archive(client, &root, &server.id, pack, progress).await?
        }
    };
    let nickname = options.nickname.as_deref();
    if let Some(nickname) = nickname {
        if cfg!(windows) && server.minecraft_version.as_deref() == Some("1.5.2") {
            freesm::prepare_legacy_java(client, &root, &instance, progress).await?;
            legacy_game::prepare(client, &root, &instance, progress).await?;
        }
        freesm::prepare_profile(&root, nickname)?;
    }
    Progress::stage(progress, "launch");
    let address = if options.singleplayer {
        None
    } else {
        server.address.as_deref()
    };
    let mut child = launcher::play(&executable, &root, &instance, address, nickname)?;
    Ok(std::thread::spawn(move || {
        let _profile_lock = profile_lock;
        let _ = child.wait();
    }))
}
async fn exit(State(state): State<Arc<App>>, headers: HeaderMap) -> Response {
    let local = match local_request(&state, &headers) {
        Ok(local) => local,
        Err(response) => return response,
    };
    let Ok(_operation) = local.operation.try_lock() else {
        return reply(
            StatusCode::CONFLICT,
            "Aguarde a preparação do modpack antes de fechar o launcher.",
        );
    };
    local.shutdown.notify_one();
    reply(
        StatusCode::OK,
        "Launcher fechado. Você pode fechar esta aba.",
    )
}

fn reply(status: StatusCode, message: &str) -> Response {
    (status, Json(serde_json::json!({ "message": message }))).into_response()
}

async fn shutdown_signal() {
    #[cfg(unix)]
    if let Ok(mut terminate) = signal::unix::signal(signal::unix::SignalKind::terminate()) {
        tokio::select! { _ = signal::ctrl_c() => {}, _ = terminate.recv() => {} }
        return;
    }
    let _ = signal::ctrl_c().await;
}
