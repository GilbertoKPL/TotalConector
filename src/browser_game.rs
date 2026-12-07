use std::sync::Arc;

use axum::{
    Router,
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::get,
};
use sha2::{Digest, Sha256};
use tokio::sync::OnceCell;

const PLATFORM_POLICY: &str = concat!(
    "default-src 'self'; script-src 'self' https://cjrtnc.leaningtech.com blob: 'unsafe-eval'; ",
    "connect-src 'self' https://cjrtnc.leaningtech.com https://piston-data.mojang.com; ",
    "style-src 'self' 'unsafe-inline' https://cjrtnc.leaningtech.com; ",
    "frame-src https://cjrtnc.leaningtech.com; img-src 'self' data: blob: https://cjrtnc.leaningtech.com; ",
    "worker-src 'self' blob:; ",
    "frame-ancestors 'none'; object-src 'none'; base-uri 'none'"
);

struct Asset {
    name: &'static str,
    url: &'static str,
    sha256: &'static str,
    bytes: OnceCell<Bytes>,
}

impl Asset {
    const fn new(name: &'static str, url: &'static str, sha256: &'static str) -> Self {
        Self {
            name,
            url,
            sha256,
            bytes: OnceCell::const_new(),
        }
    }
}

struct BrowserGame {
    client: reqwest::Client,
    assets: [Asset; 4],
}

pub fn routes(client: reqwest::Client) -> Router {
    let state = Arc::new(BrowserGame {
        client,
        assets: [
            Asset::new(
                "lwjgl.jar",
                "https://raw.githubusercontent.com/leaningtech/browsercraft/22c7b5ebfc5bea5eb16361108c0c8fc48d7b9b6f/static/lwjgl/lwjgl-2.9.3.jar",
                "527d509f60132e5b2653c7fc0f8cf299d6f698f4a8013342bef47705dc57ed3f",
            ),
            Asset::new(
                "lwjgl-util.jar",
                "https://raw.githubusercontent.com/leaningtech/browsercraft/22c7b5ebfc5bea5eb16361108c0c8fc48d7b9b6f/static/lwjgl/lwjgl_util-2.9.3.jar",
                "6f4a261384e1688a3359420efce5275c8693b822a8c6eaa1e20d5cc126a51571",
            ),
            Asset::new(
                "liblwjgl.so",
                "https://raw.githubusercontent.com/leaningtech/cheerpj-wasm-libs/0e43924a04e8550d871ed4f514b684678ad4d5bf/lwjgl2/liblwjgl.so",
                "05e637441e27d97cda8bd46ac8d6d1e58569885385389a46d2099c7c46529883",
            ),
            Asset::new(
                "libgl4es.so",
                "https://raw.githubusercontent.com/leaningtech/cheerpj-wasm-libs/0e43924a04e8550d871ed4f514b684678ad4d5bf/gl4es/libgl4es.so",
                "294d991514bf96296a113b7b7cce6a3dbd40282fa8a6b59e4acb5915a1cee63e",
            ),
        ],
    });

    Router::new()
        .route(
            "/singleplayer",
            get(|| async {
                (
                    [(header::CONTENT_SECURITY_POLICY, PLATFORM_POLICY)],
                    Html(include_str!("../web/singleplayer/index.html")),
                )
            }),
        )
        .route(
            "/singleplayer/game.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/singleplayer/game.js"),
                )
            }),
        )
        .route(
            "/singleplayer/game.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/singleplayer/game.css"),
                )
            }),
        )
        .route(
            "/singleplayer/native/lwjgl.js",
            get(|headers: HeaderMap| async move {
                let mut response = bytes_response(
                    Bytes::from_static(include_bytes!("../web/singleplayer/lwjgl.js")),
                    &headers,
                );
                response.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("text/javascript; charset=utf-8"),
                );
                response
            }),
        )
        .route("/singleplayer/assets/{name}", get(asset))
        .with_state(state)
}

async fn asset(
    State(state): State<Arc<BrowserGame>>,
    Path(name): Path<String>,
    headers: HeaderMap,
) -> Response {
    if name == "boot.jar" {
        return bytes_response(
            Bytes::from_static(include_bytes!("../web/singleplayer/boot.jar")),
            &headers,
        );
    }
    let Some(asset) = state.assets.iter().find(|asset| asset.name == name) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match asset
        .bytes
        .get_or_try_init(|| async {
            let bytes = state
                .client
                .get(asset.url)
                .send()
                .await?
                .error_for_status()?
                .bytes()
                .await?;
            anyhow::ensure!(
                format!("{:x}", Sha256::digest(&bytes)) == asset.sha256,
                "hash incorreto em {}",
                asset.name
            );
            Ok::<_, anyhow::Error>(bytes)
        })
        .await
    {
        Ok(bytes) => bytes_response(bytes.clone(), &headers),
        Err(error) => {
            eprintln!("Biblioteca do modo navegador indisponível: {error:#}");
            (StatusCode::BAD_GATEWAY, "Biblioteca gráfica indisponível").into_response()
        }
    }
}

fn bytes_response(bytes: Bytes, headers: &HeaderMap) -> Response {
    let total = bytes.len();
    let mut response = if let Some(range) = headers.get(header::RANGE) {
        if let Some((start, end)) = range
            .to_str()
            .ok()
            .and_then(|value| byte_range(value, total))
        {
            let mut response =
                (StatusCode::PARTIAL_CONTENT, bytes.slice(start..=end)).into_response();
            response.headers_mut().insert(
                header::CONTENT_RANGE,
                HeaderValue::from_str(&format!("bytes {start}-{end}/{total}")).unwrap(),
            );
            response
        } else {
            let mut response = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
            response.headers_mut().insert(
                header::CONTENT_RANGE,
                HeaderValue::from_str(&format!("bytes */{total}")).unwrap(),
            );
            return response;
        }
    } else {
        bytes.into_response()
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=86400"),
    );
    response
        .headers_mut()
        .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    response
}

fn byte_range(value: &str, total: usize) -> Option<(usize, usize)> {
    let last = total.checked_sub(1)?;
    let (start, end) = value.strip_prefix("bytes=")?.split_once('-')?;
    if start.is_empty() {
        let count: usize = end.parse().ok()?;
        return (count > 0).then(|| (total.saturating_sub(count), last));
    }
    let start: usize = start.parse().ok()?;
    let end = if end.is_empty() {
        last
    } else {
        end.parse::<usize>().ok()?.min(last)
    };
    (start <= end).then_some((start, end))
}
