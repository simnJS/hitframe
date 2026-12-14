use std::{path::Path, sync::Arc, time::Duration};

use axum::{
    Json, Router,
    extract::{
        DefaultBodyLimit, Multipart, Path as RoutePath, Query, Request, State,
        multipart::MultipartRejection, rejection::QueryRejection,
    },
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{
        Html, IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
    routing::{get, post},
};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;
use serde_json::json;
use tokio_stream::{StreamExt, wrappers::WatchStream};
use tower_http::{
    services::{ServeDir, ServeFile},
    trace::TraceLayer,
};

use crate::{
    App, bundle,
    download::MirrorMap,
    files::{
        BEATMAP_LIMIT, MULTIPART_OVERHEAD, REPLAY_LIMIT, SKIN_LIMIT, inspect_beatmap, inspect_skin,
        multipart_error, parse_options, parse_replay, persist, read_text, save_field,
    },
    model::{ApiError, ApiResult, PlayerInputs, RenderStatus, Skin, Status, valid_id},
    osu,
    store::{JobInput, StatusUpdate, create_id_dir},
    stream,
};

type AppState = State<Arc<App>>;

pub fn router(app: Arc<App>) -> Router {
    let api = Router::new()
        .route(
            "/renders",
            get(recent).post(start_render).layer(DefaultBodyLimit::max(
                (REPLAY_LIMIT + BEATMAP_LIMIT + MULTIPART_OVERHEAD) as usize,
            )),
        )
        .route("/renders/{id}", get(status))
        .route("/renders/{id}/events", get(events))
        .route("/skins/{file}", get(skin_archive))
        .route(
            "/skins",
            get(skins).merge(post(add_skin).layer(DefaultBodyLimit::max(
                (SKIN_LIMIT + MULTIPART_OVERHEAD) as usize,
            ))),
        )
        .route("/stats", get(stats))
        .fallback(|| async { ApiError::missing() })
        .method_not_allowed_fallback(|| async {
            ApiError::new(
                StatusCode::METHOD_NOT_ALLOWED,
                "bad_request",
                "HTTP method not allowed.",
            )
        })
        .layer(middleware::from_fn(|req, next| {
            cache(req, next, "no-store")
        }));
    Router::new()
        .route("/", get(index))
        .route("/v/{id}", get(share))
        .route("/media/{file}", get(media))
        .route("/media/skins/{id}/preview.jpg", get(skin_preview))
        .route("/media/{id}/stream/{file}", get(stream_file))
        .nest_service(
            "/static",
            // `.br` / `.gz` siblings (e.g. of the instant player's wasm under
            // `player/`) are sent to clients that accept them.
            ServeDir::new(&app.web)
                .append_index_html_on_directories(false)
                .precompressed_br()
                .precompressed_gzip(),
        )
        .layer(middleware::from_fn(|req, next| {
            cache(req, next, "public, max-age=300")
        }))
        .nest("/api", api)
        .nest("/auth/osu", Router::new()
            .route("/login", get(osu::login))
            .route("/callback", get(osu::callback))
            .layer(middleware::from_fn(private_auth_response)))
        .with_state(app)
        .layer(TraceLayer::new_for_http().make_span_with(|request: &Request| {
            tracing::debug_span!("request", method = %request.method(), path = request.uri().path())
        }))
}

async fn private_auth_response(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    response
}

async fn cache(request: Request, next: Next, value: &'static str) -> Response {
    let mut response = next.run(request).await;
    if response.status().is_success() {
        response
            .headers_mut()
            .entry(header::CACHE_CONTROL)
            .or_insert(HeaderValue::from_static(value));
    }
    response
}

async fn start_render(
    State(app): AppState,
    multipart: Result<Multipart, MultipartRejection>,
) -> ApiResult<impl IntoResponse> {
    let mut multipart = multipart.map_err(|_| ApiError::bad("Expected multipart/form-data."))?;
    let mut replay = None;
    let mut replay_url = None;
    let mut beatmap = None;
    let mut skin_id = None;
    let mut options = None;
    while let Some(field) = multipart.next_field().await.map_err(multipart_error)? {
        match field.name() {
            Some("replay") if replay.is_none() => {
                replay = Some(save_field(field, &app.paths.incoming, REPLAY_LIMIT).await?);
            }
            Some("replay_url") if replay_url.is_none() => {
                replay_url = Some(read_text(field).await?)
            }
            Some("beatmap") if beatmap.is_none() => {
                beatmap = Some(save_field(field, &app.paths.incoming, BEATMAP_LIMIT).await?);
            }
            Some("skin_id") if skin_id.is_none() => skin_id = Some(read_text(field).await?),
            Some("options") if options.is_none() => options = Some(read_text(field).await?),
            _ => return Err(ApiError::bad("Unexpected or duplicate render field.")),
        }
    }

    let options = parse_options(options.as_deref())?;
    let skin = app
        .skin(skin_id.as_deref().unwrap_or("default"))
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::bad("Unknown skin_id."))?;
    // The instant player wants the skin before the render starts: fetch a
    // catalog skin now rather than when the render leaves the queue.
    if let Some(entry) = app.catalog.entry(&skin.id)
        && app.catalog.needs_download(&skin.id)
    {
        let (app, entry) = (app.clone(), entry.clone());
        tokio::spawn(async move {
            if let Err(error) = app.catalog.ensure(&entry).await {
                tracing::warn!(id = entry.id(), %error, "catalog skin download failed");
            }
        });
    }
    let (replay, score_beatmap) = match (replay, replay_url.filter(|url| !url.trim().is_empty())) {
        (Some(path), None) => (path, None),
        (None, Some(url)) => app.downloads.replay(&url, &app.paths.incoming).await?,
        _ => return Err(ApiError::bad("Provide one replay file or replay_url.")),
    };

    let (replay_file, replay, beatmap_file, metadata) = tokio::task::spawn_blocking(move || {
        let parsed = parse_replay(&replay)?;
        let metadata = beatmap
            .as_ref()
            .map(|file| {
                inspect_beatmap(file, &parsed.beatmap_md5, parsed.mods.0).map_err(|error| {
                    tracing::debug!(%error, "uploaded beatmap did not match");
                    ApiError::bad("Upload a valid .osz containing the replay's beatmap difficulty.")
                })
            })
            .transpose()?;
        Ok::<_, ApiError>((replay, parsed, beatmap, metadata))
    })
    .await
    .map_err(ApiError::internal)??;

    let mirror = if metadata.is_none() {
        let from_score = score_beatmap
            .filter(|map| {
                map.beatmapset_id > 0
                    && map
                        .checksum
                        .as_ref()
                        .is_none_or(|checksum| checksum.eq_ignore_ascii_case(&replay.beatmap_md5))
            })
            .map(|map| MirrorMap {
                beatmapset_id: map.beatmapset_id,
                difficulty_rating: map.difficulty_rating,
            });
        let map = match app
            .store
            .cached_set(&replay.beatmap_md5)
            .map_err(ApiError::internal)?
            .or(from_score)
        {
            Some(map) => map,
            None => app.downloads.lookup(&replay.beatmap_md5).await?,
        };
        Some(map)
    } else {
        None
    };
    let player_set = mirror
        .as_ref()
        .map(|map| map.beatmapset_id)
        .or(metadata.as_ref().map(|map| map.beatmapset_id));
    let input = JobInput {
        options,
        mods: replay.mods.0,
        beatmapset_id: mirror.as_ref().map(|map| map.beatmapset_id),
        mirror_stars: mirror.and_then(|map| map.difficulty_rating),
    };
    let id = tokio::task::spawn_blocking(move || {
        let (id, dir) = create_id_dir(&app.paths.renders)?;
        let result = (|| {
            persist(replay_file, &dir.join("replay.osr"))?;
            if let Some(beatmap_file) = beatmap_file {
                let archive = dir.join("beatmap.osz");
                persist(beatmap_file, &archive)?;
                // The upload is deleted after the render: bundle it now.
                let bundle_path = dir.join(bundle::RENDER_BUNDLE);
                if let Err(error) = bundle::build(&archive, &replay.beatmap_md5, &bundle_path) {
                    tracing::warn!(%id, %error, "could not bundle the uploaded beatmap");
                }
            }
            let mut render = RenderStatus::new(id.clone(), &replay, skin, metadata);
            render.player = Some(PlayerInputs::new(
                &render,
                input.options.clone(),
                player_set,
            ));
            app.store.enqueue(render, input)?;
            Ok::<_, anyhow::Error>(id)
        })();
        if result.is_err() {
            let _ = std::fs::remove_dir_all(dir);
        }
        result
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(ApiError::internal)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({
            "share_url": format!("/v/{id}"), "status_url": format!("/api/renders/{id}"), "id": id,
        })),
    ))
}

fn subscribe(app: &App, id: &str) -> ApiResult<StatusUpdate> {
    if !valid_id(id) {
        return Err(ApiError::missing());
    }
    app.store
        .subscribe(id)
        .map_err(ApiError::internal)?
        .ok_or_else(ApiError::missing)
}

async fn status(
    State(app): AppState,
    RoutePath(id): RoutePath<String>,
) -> ApiResult<Json<RenderStatus>> {
    Ok(Json(subscribe(&app, &id)?.borrow().clone()))
}

async fn events(
    State(app): AppState,
    RoutePath(id): RoutePath<String>,
) -> ApiResult<impl IntoResponse> {
    let events = WatchStream::new(subscribe(&app, &id)?)
        .map(|snapshot| Event::default().event("status").json_data(snapshot));
    Ok(Sse::new(events).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))))
}

#[derive(Deserialize)]
struct RecentQuery {
    limit: Option<u32>,
    before: Option<i64>,
}

async fn recent(
    State(app): AppState,
    query: Result<Query<RecentQuery>, QueryRejection>,
) -> ApiResult<impl IntoResponse> {
    let Query(query) = query.map_err(|_| ApiError::bad("Invalid recent renders query."))?;
    let renders = app
        .store
        .recent(query.before.unwrap_or(i64::MAX), query.limit.unwrap_or(24))
        .map_err(ApiError::internal)?;
    Ok(Json(json!({ "renders": renders })))
}

async fn stats(State(app): AppState) -> ApiResult<impl IntoResponse> {
    let (total, queued, running) = app.store.stats().map_err(ApiError::internal)?;
    Ok(Json(
        json!({ "renders_total": total, "renders_queued": queued, "renders_running": running }),
    ))
}

async fn skins(State(app): AppState) -> ApiResult<impl IntoResponse> {
    let uploads = app.store.uploaded_skins().map_err(ApiError::internal)?;
    let skins: Vec<_> = std::iter::once(Skin::default())
        .chain(app.catalog.entries().map(crate::catalog::Entry::describe))
        .chain(uploads)
        .map(|mut skin| {
            if !app.catalog.needs_download(&skin.reference.id) {
                skin.preview_url = app.previews.url(&skin.reference.id);
            }
            skin
        })
        .collect();
    Ok(Json(json!({ "skins": skins })))
}

async fn skin_preview(
    State(app): AppState,
    RoutePath(id): RoutePath<String>,
    req: Request,
) -> ApiResult<Response> {
    if app.catalog.needs_download(&id) || app.skin(&id).map_err(ApiError::internal)?.is_none() {
        return Err(ApiError::missing());
    }
    let mut response = ServeFile::new(app.previews.path(&id))
        .try_call(req)
        .await
        .map_err(ApiError::internal)?
        .into_response();
    if response.status() == StatusCode::NOT_FOUND {
        return Err(ApiError::missing());
    }
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok(response)
}

async fn add_skin(
    State(app): AppState,
    multipart: Result<Multipart, MultipartRejection>,
) -> ApiResult<impl IntoResponse> {
    let mut multipart = multipart.map_err(|_| ApiError::bad("Expected multipart/form-data."))?;
    let field = multipart
        .next_field()
        .await
        .map_err(multipart_error)?
        .filter(|field| field.name() == Some("skin"))
        .ok_or_else(|| ApiError::bad("Provide a skin file."))?;
    let name = field
        .file_name()
        .and_then(|name| Path::new(name).file_stem()?.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("Custom skin")
        .to_owned();
    let file = save_field(field, &app.paths.incoming, SKIN_LIMIT).await?;
    if multipart
        .next_field()
        .await
        .map_err(multipart_error)?
        .is_some()
    {
        return Err(ApiError::bad("Provide one skin file."));
    }
    let store_app = app.clone();
    let mut skin = tokio::task::spawn_blocking(move || {
        let metadata = inspect_skin(&file, name).map_err(|error| {
            tracing::debug!(%error, "invalid skin");
            ApiError::bad("Upload a valid .osk skin archive.")
        })?;
        store_app
            .store
            .add_skin(&store_app.paths, file, metadata)
            .map_err(ApiError::internal)
    })
    .await
    .map_err(ApiError::internal)??;
    skin.preview_url = app.previews.url(&skin.reference.id);
    app.previews.schedule(&skin.reference.id);
    Ok((StatusCode::CREATED, Json(skin)))
}

async fn index(State(app): AppState) -> Response {
    html_file(&app.web.join("index.html")).await
}

async fn html_file(path: &Path) -> Response {
    match tokio::fs::read_to_string(path).await {
        Ok(html) => ([(header::CACHE_CONTROL, "no-cache")], Html(html)).into_response(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => not_found_page(),
        Err(error) => ApiError::internal(error).into_response(),
    }
}

fn not_found_page() -> Response {
    (StatusCode::NOT_FOUND, Html(
        "<!doctype html><meta charset=utf-8><title>Page not found</title><h1>Page not found</h1><a href=\"/\">Back to osu! replay renderer</a>",
    )).into_response()
}

async fn share(
    State(app): AppState,
    RoutePath(id): RoutePath<String>,
    headers: HeaderMap,
) -> Response {
    let render = match subscribe(&app, &id) {
        Ok(update) => update.borrow().clone(),
        Err(error) if error.0 == StatusCode::NOT_FOUND => return not_found_page(),
        Err(error) => return error.into_response(),
    };
    let base = app
        .public_url
        .as_ref()
        .map(|url| url.as_str().trim_end_matches('/').to_owned())
        .or_else(|| {
            let host = headers.get(header::HOST)?.to_str().ok()?;
            let authority: axum::http::uri::Authority = host.parse().ok()?;
            (!host.contains('@')).then(|| format!("http://{authority}"))
        })
        .unwrap_or_else(|| "http://localhost".into());
    let path = app.web.join("video.html");
    match tokio::fs::read_to_string(path).await {
        Ok(html) => {
            let html = html.replacen("<!--OG_META-->", &og_tags(&render, &base), 1);
            ([(header::CACHE_CONTROL, "no-cache")], Html(html)).into_response()
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => not_found_page(),
        Err(error) => ApiError::internal(error).into_response(),
    }
}

fn og_tags(render: &RenderStatus, base: &str) -> String {
    let title = match &render.beatmap {
        Some(map) => format!(
            "{} · {} - {} [{}]",
            render.replay.player_name, map.artist, map.title, map.version
        ),
        None => format!("{} · osu! replay", render.replay.player_name),
    };
    let description = format!(
        "{:.2}% accuracy · {}× combo · {} score",
        render.replay.accuracy * 100.0,
        render.replay.max_combo,
        render.replay.score
    );
    let mut tags = String::new();
    for (property, value) in [
        ("og:type", "video.other"),
        ("og:title", &title),
        ("og:description", &description),
        ("og:url", &format!("{base}{}", render.share_url)),
    ] {
        tags.push_str(&format!(
            "<meta property=\"{property}\" content=\"{}\">\n",
            escape(value)
        ));
    }
    if let Some(url) = &render.video_url {
        tags.push_str(&format!("<meta property=\"og:video\" content=\"{}\">\n<meta property=\"og:video:type\" content=\"video/mp4\">\n", escape(&format!("{base}{url}"))));
        if let Some(result) = &render.result {
            tags.push_str(&format!(
                "<meta property=\"og:video:width\" content=\"{}\">\n<meta property=\"og:video:height\" content=\"{}\">\n",
                result.width, result.height,
            ));
        }
    }
    tags.push_str(&format!(
        "<meta name=\"twitter:card\" content=\"{}\">\n<meta name=\"twitter:title\" content=\"{}\">\n<meta name=\"twitter:description\" content=\"{}\">\n",
        if render.thumbnail_url.is_some() { "summary_large_image" } else { "summary" },
        escape(&title), escape(&description),
    ));
    if let Some(url) = &render.thumbnail_url {
        let image = escape(&format!("{base}{url}"));
        tags.push_str(&format!("<meta property=\"og:image\" content=\"{image}\">\n<meta name=\"twitter:image\" content=\"{image}\">\n"));
    }
    tags
}

fn escape(text: &str) -> String {
    use std::fmt::Write as _;
    let mut output = String::new();
    for c in text.chars() {
        let value = match c {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            '\'' => "&#39;",
            c => {
                let _ = output.write_char(c);
                continue;
            }
        };
        output.push_str(value);
    }
    output
}

async fn media(
    State(app): AppState,
    RoutePath(file): RoutePath<String>,
    req: Request,
) -> ApiResult<Response> {
    let (id, extension) = file.rsplit_once('.').ok_or_else(ApiError::missing)?;
    let render = subscribe(&app, id)?.borrow().clone();
    let dir = app.paths.renders.join(id);
    let mut cache = "public, max-age=86400";
    let (file, content_type) = match extension {
        "osr" => (dir.join("replay.osr"), "application/octet-stream"),
        "mp4" if render.status == Status::Done => (dir.join("video.mp4"), "video/mp4"),
        "jpg" if render.status == Status::Done => (dir.join("thumb.jpg"), "image/jpeg"),
        "osz" => {
            cache = "public, max-age=86400, immutable";
            (
                beatmap_bundle(&app, &render).await?,
                "application/x-osu-beatmap-archive",
            )
        }
        _ => return Err(ApiError::missing()),
    };
    let mut response = ServeFile::new(file)
        .try_call(req)
        .await
        .map_err(ApiError::internal)?
        .into_response();
    if response.status() == StatusCode::NOT_FOUND {
        return Err(ApiError::missing());
    }
    if response.status().is_success() {
        let headers = response.headers_mut();
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
        headers.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
        if extension == "osr" {
            headers.insert(header::CONTENT_DISPOSITION, replay_disposition(&render));
        }
    }
    Ok(response)
}

/// The render's stripped beatmap bundle (see `bundle.rs`), built on first use.
async fn beatmap_bundle(app: &Arc<App>, render: &RenderStatus) -> ApiResult<std::path::PathBuf> {
    let (bundle_app, id, md5) = (
        app.clone(),
        render.id.clone(),
        render.replay.beatmap_md5.clone(),
    );
    let path = tokio::task::spawn_blocking(move || bundle::for_render(&bundle_app, &id, &md5))
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)?;
    path.ok_or_else(|| {
        if render.status.terminal() {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "beatmap_not_found",
                "No beatmap is available for this render.",
            )
        } else {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "beatmap_not_ready",
                "The beatmap is not downloaded yet. Retry once the render's status is rendering.",
            )
        }
    })
}

/// A skin archive for the instant player: `GET /api/skins/{id}.osk`.
async fn skin_archive(
    State(app): AppState,
    RoutePath(file): RoutePath<String>,
    req: Request,
) -> ApiResult<Response> {
    let id = file
        .strip_suffix(".osk")
        .ok_or_else(ApiError::skin_missing)?;
    if id == "default" {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "builtin_skin",
            "The default skin has no archive: it is built into the player.",
        ));
    }
    if app.catalog.needs_download(id) {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "skin_not_ready",
            "The skin is not downloaded yet. Retry in a moment.",
        ));
    }
    // Catalog IDs and stored upload IDs are safe folder names.
    if app.catalog.entry(id).is_none() && app.store.skin(id).map_err(ApiError::internal)?.is_none()
    {
        return Err(ApiError::skin_missing());
    }
    let mut response = ServeFile::new(app.paths.skins.join(id).join("skin.osk"))
        .try_call(req)
        .await
        .map_err(ApiError::internal)?
        .into_response();
    if response.status() == StatusCode::NOT_FOUND {
        return Err(ApiError::skin_missing());
    }
    if response.status().is_success() {
        let headers = response.headers_mut();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/x-osu-skin-archive"),
        );
        headers.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        // An ID always names the same archive (uploads are content-addressed,
        // catalog entries pinned by SHA-256).
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=86400, immutable"),
        );
    }
    Ok(response)
}

/// Live HLS stream of a render (see `stream.rs`): the playlist is read whole
/// and never cached (it grows; second-precision validators would serve stale
/// copies), segments never change once listed.
async fn stream_file(
    State(app): AppState,
    RoutePath((id, file)): RoutePath<(String, String)>,
    req: Request,
) -> ApiResult<Response> {
    subscribe(&app, &id)?;
    let content_type = stream::content_type(&file).ok_or_else(ApiError::missing)?;
    let path = stream::dir(&app, &id).join(&file);
    let mut response = if file == stream::PLAYLIST {
        match tokio::fs::read(&path).await {
            Ok(playlist) => (
                [(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"))],
                playlist,
            )
                .into_response(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(ApiError::missing());
            }
            Err(error) => return Err(ApiError::internal(error)),
        }
    } else {
        let mut response = ServeFile::new(path)
            .try_call(req)
            .await
            .map_err(ApiError::internal)?
            .into_response();
        if response.status() == StatusCode::NOT_FOUND {
            return Err(ApiError::missing());
        }
        if response.status().is_success() {
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=31536000, immutable"),
            );
        }
        response
    };
    if response.status().is_success() {
        let headers = response.headers_mut();
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
        headers.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
    }
    Ok(response)
}

fn replay_disposition(render: &RenderStatus) -> HeaderValue {
    let replay = &render.replay;
    let filename = match &render.beatmap {
        Some(map) => format!(
            "{} - {} - {} [{}]",
            replay.player_name, map.artist, map.title, map.version
        ),
        None => replay.player_name.clone(),
    };
    let filename: String = filename
        .chars()
        .take(180)
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | '"') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let unicode = utf8_percent_encode(&filename, NON_ALPHANUMERIC);
    // Browsers that don't implement filename* still get a filesystem-safe name.
    let ascii: String = filename
        .chars()
        .map(|c| if c.is_ascii() { c } else { '_' })
        .collect();
    HeaderValue::from_str(&format!(
        "attachment; filename=\"{ascii}.osr\"; filename*=UTF-8''{unicode}.osr"
    ))
    .expect("ASCII attachment header")
}
