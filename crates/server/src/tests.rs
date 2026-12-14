use std::{
    io::{Cursor, Write},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
    response::Response,
};
use osu_pipeline::{RenderOptions, Stage, osr};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tower::ServiceExt;

use crate::{
    App, Config,
    model::{RenderStatus, Skin, Status},
    queue, routes,
    store::{JobInput, Store},
};

const REPLAY: &[u8] = include_bytes!("../../../testdata/replays/sad-depression-lazer.osr");

fn config(dir: &TempDir) -> Config {
    Config {
        port: 0,
        data: dir.path().join("data"),
        web: dir.path().join("web"),
        concurrency: 1,
        public_url: Some("https://replays.example".parse().unwrap()),
        osu: None,
        fake_render: Some(queue::FakeRender {
            duration_s: 4.0,
            speed: 2.0,
        }),
        stream_keep: Duration::from_secs(3600),
        catalog_path: None,
        skin_prefetch: 0,
    }
}

fn app(dir: &TempDir) -> (Arc<App>, Router) {
    let config = config(dir);
    std::fs::create_dir(&config.web).unwrap();
    std::fs::write(config.web.join("index.html"), "<h1>Replay renderer</h1>").unwrap();
    std::fs::write(
        config.web.join("video.html"),
        "<head><!--OG_META--></head><body>Replay</body>",
    )
    .unwrap();
    let app = App::open(config).unwrap();
    let router = routes::router(app.clone());
    (app, router)
}

async fn get(router: &Router, path: &str) -> Response {
    router
        .clone()
        .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        .await
        .unwrap()
}

async fn bytes(response: Response) -> axum::body::Bytes {
    to_bytes(response.into_body(), 1024 * 1024).await.unwrap()
}

async fn json(response: Response) -> Value {
    serde_json::from_slice(&bytes(response).await).unwrap()
}

async fn post(router: &Router, path: &str, fields: &[(&str, Option<&str>, &[u8])]) -> Response {
    const BOUNDARY: &str = "osu-replay-server-test-boundary";
    let mut body = Vec::new();
    for (name, filename, content) in fields {
        write!(
            body,
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\""
        )
        .unwrap();
        if let Some(filename) = filename {
            write!(body, "; filename=\"{filename}\"").unwrap();
        }
        body.extend_from_slice(b"\r\n\r\n");
        body.extend_from_slice(content);
        body.extend_from_slice(b"\r\n");
    }
    write!(body, "--{BOUNDARY}--\r\n").unwrap();
    let request = Request::post(path)
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={BOUNDARY}"),
        )
        .body(Body::from(body))
        .unwrap();
    router.clone().oneshot(request).await.unwrap()
}

#[tokio::test]
async fn validation_errors() {
    let dir = TempDir::new().unwrap();
    let (_, router) = app(&dir);
    let response = post(
        &router,
        "/api/renders",
        &[("replay", Some("bad.osr"), b"garbage")],
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(json(response).await["error"], "invalid_replay");

    let mut taiko = REPLAY.to_vec();
    taiko[0] = 1;
    let response = post(
        &router,
        "/api/renders",
        &[("replay", Some("taiko.osr"), &taiko)],
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(json(response).await["error"], "not_osu_standard");

    let response = post(
        &router,
        "/api/renders",
        &[
            ("replay", Some("test.osr"), REPLAY),
            ("options", None, br#"{"render":{"fps":29}}"#),
        ],
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json(response).await["error"], "bad_request");

    let response = post(
        &router,
        "/api/renders",
        &[("replay_url", None, b"https://osu.ppy.sh/scores/osu/42")],
    )
    .await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(json(response).await["error"], "osu_api_not_configured");

    let response = post(
        &router,
        "/api/renders",
        &[("replay_url", None, b"http://127.0.0.1/test.osr")],
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json(response).await["error"], "replay_url_unsupported");

    let oversize = vec![0; crate::files::REPLAY_LIMIT as usize + 1];
    let response = post(
        &router,
        "/api/renders",
        &[("replay", Some("long.osr"), &oversize)],
    )
    .await;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(json(response).await["error"], "too_large");
}

#[tokio::test]
async fn upload_to_share_and_range() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/cache/757410.osz");
    let archive = match std::fs::read(fixture) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("run scripts/fetch-testdata.sh to exercise the uploaded beatmap flow");
            return;
        }
        Err(error) => panic!("read beatmap fixture: {error}"),
    };
    let dir = TempDir::new().unwrap();
    let (app, router) = app(&dir);
    let index = get(&router, "/").await;
    assert_eq!(index.status(), StatusCode::OK);
    let response = post(
        &router,
        "/api/renders",
        &[
            ("replay", Some("test.osr"), REPLAY),
            ("beatmap", Some("757410.osz"), &archive),
            (
                "options",
                None,
                br#"{"render":{"width":320,"height":180,"fps":30}}"#,
            ),
        ],
    )
    .await;
    let response_status = response.status();
    let accepted = json(response).await;
    assert_eq!(response_status, StatusCode::ACCEPTED, "{accepted}");

    let id = accepted["id"].as_str().unwrap();
    let status_path = accepted["status_url"].as_str().unwrap();
    let share_path = accepted["share_url"].as_str().unwrap();
    assert!(crate::model::valid_id(id));
    let initial = json(get(&router, status_path).await).await;
    assert_eq!(initial["status"], "queued");
    assert_eq!(initial["queue_position"], 0);

    // The instant player's inputs exist before the render starts.
    let player = &initial["player"];
    assert_eq!(player["beatmap_bundle_url"], format!("/media/{id}.osz"));
    assert_eq!(player["replay_url"], format!("/media/{id}.osr"));
    assert_eq!(player["beatmap_md5"], initial["replay"]["beatmap_md5"]);
    assert_eq!(player["beatmapset_id"], 757410);
    assert_eq!(player["skin_id"], "default");
    assert_eq!(player["skin_url"], Value::Null);
    assert_eq!(player["options"]["render"]["width"], 320);
    assert_eq!(player["options"]["render"]["fps"], 30);
    let bundle = get(&router, &format!("/media/{id}.osz")).await;
    assert_eq!(bundle.status(), StatusCode::OK);
    assert_eq!(
        bundle.headers()[header::CACHE_CONTROL],
        "public, max-age=86400, immutable"
    );
    let bundle = to_bytes(bundle.into_body(), 64 << 20).await.unwrap();
    let mut entries: Vec<_> = zip::ZipArchive::new(Cursor::new(&bundle))
        .unwrap()
        .file_names()
        .map(|name| name.unwrap().into_owned())
        .collect();
    entries.sort();
    assert_eq!(
        entries,
        [
            "5lpeg6z6kmtz.png",
            "XXXTENTACION - SAD! (Chromoxx) [Depression].osu",
            "audio.mp3"
        ]
    );
    assert!(bundle.len() < archive.len());
    let stream = get(&router, &format!("{status_path}/events")).await;
    assert_eq!(stream.headers()[header::CONTENT_TYPE], "text/event-stream");

    let dispatcher = tokio::spawn(queue::dispatch(app.clone(), 1));
    let done = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let current = json(get(&router, status_path).await).await;
            if current["status"] == "done" || current["status"] == "failed" {
                break current;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(done["status"], "done", "{done}");
    assert_eq!(done["beatmap"]["beatmapset_id"], 757410);
    assert_eq!(done["result"]["width"], 320);
    assert_eq!(done["result"]["fps"], 30);
    assert!(!app.paths.renders.join(id).join("work").exists());

    let events = tokio::time::timeout(Duration::from_secs(2), bytes(stream))
        .await
        .unwrap();
    let events = std::str::from_utf8(&events).unwrap();
    assert!(events.contains("event: status"));
    assert!(events.contains("\"status\":\"done\""));
    let terminal_events = bytes(get(&router, &format!("{status_path}/events")).await).await;
    assert!(
        std::str::from_utf8(&terminal_events)
            .unwrap()
            .contains("\"status\":\"done\"")
    );

    let request = Request::get(done["video_url"].as_str().unwrap())
        .header(header::RANGE, "bytes=0-31")
        .body(Body::empty())
        .unwrap();
    let video = router.clone().oneshot(request).await.unwrap();
    assert_eq!(video.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(video.headers()[header::CONTENT_TYPE], "video/mp4");
    let video = bytes(video).await;
    assert_eq!(video.len(), 32);
    assert_eq!(&video[4..8], b"ftyp");
    let thumb = get(&router, done["thumbnail_url"].as_str().unwrap()).await;
    assert_eq!(thumb.headers()[header::CONTENT_TYPE], "image/jpeg");
    assert_eq!(&bytes(thumb).await[..2], &[0xFF, 0xD8]);

    // The uploaded .osz is gone after the render; its bundle stays.
    assert!(!app.paths.renders.join(id).join("beatmap.osz").exists());
    let after = get(
        &router,
        done["player"]["beatmap_bundle_url"].as_str().unwrap(),
    )
    .await;
    assert_eq!(after.status(), StatusCode::OK);
    assert_eq!(to_bytes(after.into_body(), 64 << 20).await.unwrap(), bundle);

    let replay = get(&router, done["replay_url"].as_str().unwrap()).await;
    let filename = replay.headers()[header::CONTENT_DISPOSITION]
        .to_str()
        .unwrap();
    assert!(filename.contains("XXXTENTACION - SAD! [Depression].osr"));
    assert_eq!(bytes(replay).await, REPLAY);

    let share = get(&router, share_path).await;
    assert_eq!(share.status(), StatusCode::OK);
    let html = String::from_utf8(bytes(share).await.to_vec()).unwrap();
    assert!(html.contains(&format!(
        "property=\"og:video\" content=\"https://replays.example/media/{id}.mp4\""
    )));
    assert!(!html.contains("<!--OG_META-->"));
    assert_eq!(
        get(&router, "/v/abcd1234").await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        json(get(&router, "/api/renders?limit=1").await).await["renders"][0]["id"],
        id
    );
    assert_eq!(
        json(get(&router, "/api/stats").await).await["renders_total"],
        1
    );
    dispatcher.abort();
}

/// Progressive playback in fake render mode: the live HLS stream is announced
/// and served while the render runs, then the MP4 takes over.
#[tokio::test]
async fn live_stream_while_rendering() {
    let dir = TempDir::new().unwrap();
    let (app, router) = app(&dir);
    let id = "live1234";
    let render_dir = app.paths.renders.join(id);
    std::fs::create_dir(&render_dir).unwrap();
    std::fs::write(render_dir.join("replay.osr"), REPLAY).unwrap();
    let mut options = RenderOptions::default();
    options.render.width = 320;
    options.render.height = 180;
    options.render.fps = 30;
    let replay = osr::parse(REPLAY).unwrap();
    app.store
        .enqueue(
            RenderStatus::new(id.into(), &replay, Skin::default().reference, None),
            JobInput {
                options,
                beatmapset_id: None,
                mirror_stars: None,
                mods: 0,
            },
        )
        .unwrap();
    let status_path = format!("/api/renders/{id}");
    let playlist_path = format!("/media/{id}/stream/stream.m3u8");
    let initial = json(get(&router, &status_path).await).await;
    assert_eq!(initial["stream_url"], Value::Null);
    assert_eq!(
        get(&router, &playlist_path).await.status(),
        StatusCode::NOT_FOUND
    );
    // Read live like a browser would: a watch channel only keeps the latest status.
    let events = tokio::spawn(bytes(get(&router, &format!("{status_path}/events")).await));

    let dispatcher = tokio::spawn(queue::dispatch(app.clone(), 1));
    let live = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let current = json(get(&router, &status_path).await).await;
            if !current["stream_url"].is_null() || current["status"] == "done" {
                break current;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(live["status"], "rendering", "{live}");
    assert_eq!(live["stream_url"], playlist_path.as_str());
    assert_eq!(live["video_duration_s"], 4.0);

    // Mid-render: the playlist is a growing EVENT playlist, never cached.
    let playlist = get(&router, &playlist_path).await;
    assert_eq!(playlist.status(), StatusCode::OK);
    assert_eq!(
        playlist.headers()[header::CONTENT_TYPE],
        "application/vnd.apple.mpegurl"
    );
    assert_eq!(playlist.headers()[header::CACHE_CONTROL], "no-cache");
    assert!(!playlist.headers().contains_key(header::LAST_MODIFIED));
    let text = String::from_utf8(bytes(playlist).await.to_vec()).unwrap();
    assert!(text.starts_with("#EXTM3U"), "{text}");
    assert!(text.contains("#EXT-X-PLAYLIST-TYPE:EVENT"), "{text}");
    assert!(!text.contains("#EXT-X-ENDLIST"), "{text}");
    assert_eq!(
        json(get(&router, &status_path).await).await["status"],
        "rendering"
    );
    let segment = text
        .lines()
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .unwrap();
    let response = get(&router, &format!("/media/{id}/stream/{segment}")).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "video/iso.segment"
    );
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "public, max-age=31536000, immutable"
    );
    assert!(!bytes(response).await.is_empty());
    let init = get(&router, &format!("/media/{id}/stream/init.mp4")).await;
    assert_eq!(init.status(), StatusCode::OK);
    assert_eq!(init.headers()[header::CONTENT_TYPE], "video/mp4");
    assert_eq!(&bytes(init).await[4..8], b"ftyp");
    for bad in [
        format!("/media/{id}/stream/stream.m3u8.tmp"),
        format!("/media/{id}/stream/..%2Freplay.osr"),
        format!("/media/{id}/stream/.hidden.m4s"),
        "/media/abcd1234/stream/stream.m3u8".into(),
    ] {
        assert_eq!(
            get(&router, &bad).await.status(),
            StatusCode::NOT_FOUND,
            "{bad}"
        );
    }

    let done = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let current = json(get(&router, &status_path).await).await;
            if current["status"] == "done" || current["status"] == "failed" {
                break current;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(done["status"], "done", "{done}");
    assert_eq!(done["stream_url"], Value::Null);
    assert_eq!(done["video_duration_s"], 4.0);
    assert_eq!(done["result"]["video_duration_s"], 4.0);
    let events = tokio::time::timeout(Duration::from_secs(2), events)
        .await
        .unwrap()
        .unwrap();
    let events = std::str::from_utf8(&events).unwrap();
    assert!(events.contains(&format!("\"stream_url\":\"{playlist_path}\"")));

    // Still served after done for viewers on it, now complete.
    let text = String::from_utf8(bytes(get(&router, &playlist_path).await).await.to_vec()).unwrap();
    assert!(text.trim_end().ends_with("#EXT-X-ENDLIST"), "{text}");
    let segments = text.lines().filter(|l| !l.starts_with('#')).count();
    assert!(segments >= 4, "{text}");
    let video = get(&router, done["video_url"].as_str().unwrap()).await;
    assert_eq!(video.status(), StatusCode::OK);
    assert_eq!(&bytes(video).await[4..8], b"ftyp");

    // Kept while young, removed once expired.
    crate::stream::sweep(&app, Duration::from_secs(3600)).unwrap();
    assert_eq!(get(&router, &playlist_path).await.status(), StatusCode::OK);
    crate::stream::sweep(&app, Duration::ZERO).unwrap();
    assert!(!render_dir.join("stream").exists());
    assert!(render_dir.join("video.mp4").exists());
    assert_eq!(
        get(&router, &playlist_path).await.status(),
        StatusCode::NOT_FOUND
    );
    dispatcher.abort();
}

#[tokio::test]
async fn uploaded_skin_is_listed_once() {
    let dir = TempDir::new().unwrap();
    let (_, router) = app(&dir);
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("Nested/Skin.ini", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"[General]\nName: Test Skin\nAuthor: Example\n[Fonts]\nName: Ignored\n")
        .unwrap();
    let archive = zip.finish().unwrap().into_inner();

    let first = post(
        &router,
        "/api/skins",
        &[("skin", Some("test.osk"), &archive)],
    )
    .await;
    assert_eq!(first.status(), StatusCode::CREATED);
    let first = json(first).await;
    assert_eq!(first["name"], "Test Skin");
    assert_eq!(first["author"], "Example");
    let second = post(
        &router,
        "/api/skins",
        &[("skin", Some("duplicate.osk"), &archive)],
    )
    .await;
    let library = json(get(&router, "/api/skins").await).await;
    assert_eq!(library["skins"].as_array().unwrap().len(), 2);
    assert_eq!(library["skins"][0]["id"], "default");
    assert_eq!(first["source"], "upload");
    assert_eq!(first["popularity"], Value::Null);
    for mut skin in [json(second).await, library["skins"][1].clone()] {
        // The background worker may publish the preview between requests.
        skin["preview_url"] = Value::Null;
        assert_eq!(skin, first);
    }
}

fn catalog_entry(id: &str, url: &str, popularity: u64, contents: &[u8]) -> Value {
    json!({
        "id": id, "name": id, "author": "Example", "source_url": url,
        "popularity": popularity, "tags": ["clean"],
        "size": contents.len(), "sha256": format!("{:x}", Sha256::digest(contents)),
    })
}

fn app_with_catalog(dir: &TempDir, entries: Value) -> Arc<App> {
    let path = dir.path().join("catalog.json");
    std::fs::write(&path, entries.to_string()).unwrap();
    let mut config = config(dir);
    config.catalog_path = Some(path);
    App::open(config).unwrap()
}

#[tokio::test]
async fn catalog_skins_are_listed_by_popularity_and_serve_previews() {
    let dir = TempDir::new().unwrap();
    let fixture_url = "https://example.test/skin.osk";
    let app = app_with_catalog(
        &dir,
        json!([
            catalog_entry("second-skin", fixture_url, 12, b"example"),
            catalog_entry("first-skin", fixture_url, 34, b"example")
        ]),
    );
    let router = routes::router(app.clone());
    let library = json(get(&router, "/api/skins").await).await;
    let skins = library["skins"].as_array().unwrap();
    assert_eq!(skins.len(), 3);
    assert_eq!(skins[0]["id"], "default");
    assert_eq!(skins[0]["source"], "builtin");
    assert_eq!(skins[1]["id"], "first-skin");
    assert_eq!(skins[1]["source"], "catalog");
    assert_eq!(skins[1]["popularity"], 34);
    assert_eq!(skins[1]["tags"], json!(["clean"]));
    assert_eq!(skins[1]["preview_url"], Value::Null);
    assert_eq!(skins[2]["id"], "second-skin");

    let url = "/media/skins/default/preview.jpg";
    assert_eq!(get(&router, url).await.status(), StatusCode::NOT_FOUND);
    let path = app.previews.path("default");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    image::RgbImage::new(640, 360).save(&path).unwrap();
    let library = json(get(&router, "/api/skins").await).await;
    assert_eq!(library["skins"][0]["preview_url"], url);
    let preview = get(&router, url).await;
    assert_eq!(preview.status(), StatusCode::OK);
    assert_eq!(preview.headers()[header::CONTENT_TYPE], "image/jpeg");
    assert_eq!(bytes(preview).await, std::fs::read(path).unwrap());
}

#[tokio::test]
async fn catalog_first_use_shares_download_and_rejects_bad_sha256() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    archive
        .start_file("skin.ini", zip::write::SimpleFileOptions::default())
        .unwrap();
    archive
        .write_all(b"[General]\nName: Catalog example")
        .unwrap();
    let archive: Arc<[u8]> = archive.finish().unwrap().into_inner().into();
    let requests = Arc::new(AtomicUsize::new(0));
    let mock = Router::new().route(
        "/skin.osk",
        axum::routing::get({
            let requests = requests.clone();
            let archive = archive.clone();
            move |headers: axum::http::HeaderMap| async move {
                assert_eq!(headers[header::USER_AGENT], crate::download::AGENT);
                requests.fetch_add(1, Ordering::Relaxed);
                archive.to_vec()
            }
        }),
    );
    let listener = mock_listener().await;
    let url = format!("http://{}/skin.osk", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });

    let dir = TempDir::new().unwrap();
    let good = catalog_entry("shared-skin", &url, 12, &archive);
    let mut bad = catalog_entry("bad-hash", &url, 34, &archive);
    bad["sha256"] = json!("0".repeat(64));
    let entries = json!([good, bad]);
    let app = app_with_catalog(&dir, entries.clone());
    let entry = app.catalog.entry("shared-skin").unwrap();
    assert!(app.catalog.needs_download(entry.id()));
    let (a, b) = tokio::join!(app.catalog.ensure(entry), app.catalog.ensure(entry));
    let path = a.unwrap();
    assert_eq!(path, b.unwrap());
    assert_eq!(path, app.paths.skins.join("shared-skin/skin.osk"));
    assert_eq!(std::fs::read(&path).unwrap(), &*archive);
    assert!(!app.catalog.needs_download(entry.id()));
    assert_eq!(requests.load(Ordering::Relaxed), 1);
    let restarted = app_with_catalog(&dir, entries);
    let entry = restarted.catalog.entry("shared-skin").unwrap();
    assert_eq!(restarted.catalog.ensure(entry).await.unwrap(), path);
    assert_eq!(requests.load(Ordering::Relaxed), 1);

    let entry = app.catalog.entry("bad-hash").unwrap();
    let (a, b) = tokio::join!(app.catalog.ensure(entry), app.catalog.ensure(entry));
    for result in [a, b] {
        assert!(result.unwrap_err().to_string().contains("SHA-256 mismatch"));
    }
    assert!(!app.paths.skins.join("bad-hash/skin.osk").exists());
    assert_eq!(requests.load(Ordering::Relaxed), 2);
    server.abort();
}

async fn mock_listener() -> tokio::net::TcpListener {
    let base = std::env::var("HANGAR_PORT_BASE").map_or(21080, |port| port.parse().unwrap());
    let count = std::env::var("HANGAR_PORT_COUNT").map_or(20, |count| count.parse().unwrap());
    for port in base..base + count {
        if let Ok(bound) = tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
            return bound;
        }
    }
    panic!("bind mock HTTP server on a reserved port");
}

#[test]
fn queued_and_interrupted_renders_recover_in_fifo_order() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("renders.sqlite3");
    let store = Store::open(&db).unwrap();
    let replay = osr::parse(REPLAY).unwrap();
    for id in ["first123", "second12", "third123"] {
        let job = JobInput {
            options: RenderOptions::default(),
            beatmapset_id: None,
            mirror_stars: None,
            mods: 0,
        };
        let status = RenderStatus::new(id.into(), &replay, Skin::default().reference, None);
        store.enqueue(status, job).unwrap();
    }
    let (mut first, _) = store.next(|_| false).unwrap().unwrap();
    first.status = Status::Rendering;
    first.stage = Some(Stage::Rendering);
    first.progress = 0.6;
    store.publish(&first).unwrap();
    assert_eq!(
        store
            .subscribe("second12")
            .unwrap()
            .unwrap()
            .borrow()
            .queue_position,
        Some(0)
    );
    drop(store);

    let store = Store::open(&db).unwrap();
    let rerender = store
        .subscribe("first123")
        .unwrap()
        .unwrap()
        .borrow()
        .clone();
    assert_eq!(rerender.status, Status::Queued);
    assert_eq!(rerender.stage, None);
    assert_eq!(rerender.progress, 0.0);
    assert_eq!(rerender.queue_position, Some(0));
    for id in ["first123", "second12", "third123"] {
        assert_eq!(store.next(|_| false).unwrap().unwrap().0.id, id);
    }
    assert!(store.next(|_| false).unwrap().is_none());
}

#[tokio::test]
async fn osu_oauth_links_refreshes_and_downloads_scores() {
    use axum::{
        Json,
        extract::State,
        routing::{get as get_route, post as post_route},
    };
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let refreshes = Arc::new(AtomicUsize::new(0));
    let mock = Router::new()
        .route("/oauth/token", post_route(
            |State(refreshes): State<Arc<AtomicUsize>>, Json(body): Json<Value>| async move {
                assert_eq!(body["client_id"], 123);
                assert_eq!(body["client_secret"], "test-client-secret");
                match body["grant_type"].as_str().unwrap() {
                    "authorization_code" => {
                        assert_eq!(body["code"], "test-authorization-code");
                        assert_eq!(body["redirect_uri"], "https://replays.example/auth/osu/callback");
                        Json(json!({ "access_token": "initial-access", "refresh_token": "initial-refresh", "expires_in": 0 }))
                    }
                    "refresh_token" => {
                        assert_eq!(body["refresh_token"], "initial-refresh");
                        refreshes.fetch_add(1, Ordering::SeqCst);
                        Json(json!({ "access_token": "new-access", "refresh_token": "new-refresh", "expires_in": 3600 }))
                    }
                    grant_type => panic!("unexpected grant: {grant_type}"),
                }
            },
        ))
        .route("/api/v2/me", get_route(|headers: axum::http::HeaderMap| async move {
            assert_eq!(headers[header::AUTHORIZATION], "Bearer initial-access");
            Json(json!({ "username": "Mock Operator" }))
        }))
        .route("/api/v2/scores/7781830404", get_route(mock_standard_score))
        .route("/api/v2/scores/osu/42", get_route(mock_standard_score))
        .route("/api/v2/scores/7781830404/download", get_route(mock_replay_download))
        .route("/api/v2/scores/osu/42/download", get_route(mock_replay_download))
        .route("/api/v2/scores/43", get_route(|headers: axum::http::HeaderMap| async move {
            assert_eq!(headers[header::AUTHORIZATION], "Bearer new-access");
            Json(json!({ "ruleset_id": 1 }))
        }))
        .with_state(refreshes.clone());

    let listener = mock_listener().await;
    let api_base = format!("http://{}", listener.local_addr().unwrap());
    let mock_server = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });

    let dir = TempDir::new().unwrap();
    let config = || {
        let mut config = config(&dir);
        config.osu = Some(crate::osu::Config {
            id: 123,
            secret: "test-client-secret".into(),
            api_base: api_base.parse().unwrap(),
            redirect_uri: "https://replays.example/auth/osu/callback".parse().unwrap(),
            admin_token: Some("test-admin-token".into()),
        });
        config
    };
    let app = App::open(config()).unwrap();
    let router = routes::router(app);
    let response = post(
        &router,
        "/api/renders",
        &[("replay_url", None, b"https://osu.ppy.sh/scores/7781830404")],
    )
    .await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let missing = json(response).await;
    assert_eq!(missing["error"], "osu_api_not_configured");
    assert!(
        missing["message"]
            .as_str()
            .unwrap()
            .contains("/auth/osu/login")
    );

    let denied = get(&router, "/auth/osu/login?token=wrong").await;
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    let login = get(&router, "/auth/osu/login?token=test-admin-token").await;
    assert_eq!(login.status(), StatusCode::SEE_OTHER);
    assert_eq!(login.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(login.headers()[header::REFERRER_POLICY], "no-referrer");
    let location = login.headers()[header::LOCATION].to_str().unwrap();
    assert!(location.contains("scope=public%20identify"));
    let redirect = url::Url::parse(location).unwrap();
    assert_eq!(redirect.path(), "/oauth/authorize");
    let query: std::collections::HashMap<_, _> = redirect.query_pairs().collect();
    assert_eq!(query["client_id"], "123");
    assert_eq!(query["response_type"], "code");
    assert_eq!(
        query["redirect_uri"],
        "https://replays.example/auth/osu/callback"
    );
    let cookie = login.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(
        cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax") && cookie.contains("Secure")
    );
    let cookie = cookie.split(';').next().unwrap();
    let callback =
        |state: &str| format!("/auth/osu/callback?code=test-authorization-code&state={state}");

    let wrong_state = router
        .clone()
        .oneshot(
            Request::get(callback("wrong"))
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(wrong_state.status(), StatusCode::BAD_REQUEST);
    let callback_url = callback(&query["state"]);
    assert_eq!(
        get(&router, &callback_url).await.status(),
        StatusCode::BAD_REQUEST
    );
    let valid_callback = || {
        Request::get(&callback_url)
            .header(header::COOKIE, cookie)
            .body(Body::empty())
            .unwrap()
    };
    let linked = router.clone().oneshot(valid_callback()).await.unwrap();
    assert_eq!(linked.status(), StatusCode::OK);
    assert_eq!(bytes(linked).await, "osu! account linked as Mock Operator");
    assert_eq!(
        router
            .clone()
            .oneshot(valid_callback())
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    drop(router);

    let token_path = config().data.join("osu_token.json");
    let initial: Value = serde_json::from_slice(&std::fs::read(&token_path).unwrap()).unwrap();
    assert_eq!(initial["refresh_token"], "initial-refresh");
    let app = App::open(config()).unwrap();
    let router = routes::router(app.clone());
    let global = [(
        "replay_url",
        None,
        b"https://osu.ppy.sh/scores/7781830404/download?x=3".as_slice(),
    )];
    let legacy = [("replay_url", None, b"osu.ppy.sh/scores/osu/42/".as_slice())];
    let (global, legacy) = tokio::join!(
        post(&router, "/api/renders", &global),
        post(&router, "/api/renders", &legacy),
    );
    for response in [global, legacy] {
        let status = response.status();
        let body = json(response).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        let status = json(get(&router, body["status_url"].as_str().unwrap()).await).await;
        assert_eq!(
            status["replay"]["beatmap_md5"],
            "78f28c0528a9cff8ffbd8618bd66f2a4"
        );
    }
    assert_eq!(refreshes.load(Ordering::SeqCst), 1);
    let rotated: Value = serde_json::from_slice(&std::fs::read(&token_path).unwrap()).unwrap();
    assert_eq!(rotated["access_token"], "new-access");
    assert_eq!(rotated["refresh_token"], "new-refresh");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(token_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    for _ in 0..2 {
        let (_, queued) = app.store.next(|_| false).unwrap().unwrap();
        assert_eq!(queued.beatmapset_id, Some(757410));
    }
    let wrong_mode = post(
        &router,
        "/api/renders",
        &[("replay_url", None, b"https://osu.ppy.sh/scores/43")],
    )
    .await;
    assert_eq!(wrong_mode.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(json(wrong_mode).await["error"], "not_osu_standard");

    mock_server.abort();
}

async fn mock_standard_score(headers: axum::http::HeaderMap) -> axum::Json<Value> {
    assert_eq!(headers[header::AUTHORIZATION], "Bearer new-access");
    axum::Json(serde_json::json!({
        "ruleset_id": 0,
        "beatmap": { "checksum": "78f28c0528a9cff8ffbd8618bd66f2a4", "beatmapset_id": 757410 }
    }))
}

async fn mock_replay_download(headers: axum::http::HeaderMap) -> &'static [u8] {
    assert_eq!(headers[header::AUTHORIZATION], "Bearer new-access");
    REPLAY
}

fn osz(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// A mirror map: the bundle is 404 until the renderer caches the set, then
/// built once from it, stripped, and served with Range and cache headers.
#[tokio::test]
async fn beatmap_bundle_from_the_mirror_cache() {
    let dir = TempDir::new().unwrap();
    let (app, router) = app(&dir);
    let osu = "osu file format v14\n\n[General]\nAudioFilename: audio.mp3\n\n\
        [Events]\n0,0,\"bg.jpg\",0,0\nVideo,0,\"video.mp4\"\n\n\
        [TimingPoints]\n0,500,4,2,1,60,1,0\n\n[HitObjects]\n256,192,500,1,0,0:0:0:0:\n";
    let md5 = format!("{:x}", md5::compute(osu));
    let id = "mirror12";
    let replay = osr::parse(REPLAY).unwrap();
    let mut render = RenderStatus::new(id.into(), &replay, Skin::default().reference, None);
    render.replay.beatmap_md5 = md5.clone();
    app.store
        .enqueue(
            render,
            JobInput {
                options: RenderOptions::default(),
                beatmapset_id: Some(4242),
                mirror_stars: None,
                mods: 0,
            },
        )
        .unwrap();
    let path = format!("/media/{id}.osz");

    let missing = get(&router, &path).await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(json(missing).await["error"], "beatmap_not_ready");
    // The set is known but its archive is not on disk (yet).
    app.store.remember_set(&md5, 4242, None).unwrap();
    assert_eq!(get(&router, &path).await.status(), StatusCode::NOT_FOUND);

    let archive = osz(&[
        ("Map [Hard].osu", osu.as_bytes()),
        ("Map [Easy].osu", b"osu file format v14\n"),
        ("audio.mp3", b"music"),
        ("bg.jpg", b"jpeg"),
        ("video.mp4", &[0; 4096]),
        ("Map.osb", b"[Events]\n"),
        ("normal-hitclap.wav", b"custom sample"),
        ("soft-hitclap2.wav", b"unused sample"),
    ]);
    std::fs::write(app.paths.beatmaps.join("4242.osz"), &archive).unwrap();

    let response = get(&router, &path).await;
    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers();
    assert_eq!(
        headers[header::CONTENT_TYPE],
        "application/x-osu-beatmap-archive"
    );
    assert_eq!(
        headers[header::CACHE_CONTROL],
        "public, max-age=86400, immutable"
    );
    assert_eq!(headers[header::ACCEPT_RANGES], "bytes");
    let bundle = bytes(response).await;
    assert!(bundle.len() < archive.len());
    let mut zip = zip::ZipArchive::new(Cursor::new(&bundle)).unwrap();
    let mut names: Vec<_> = zip
        .file_names()
        .map(|name| name.unwrap().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "Map [Hard].osu",
            "audio.mp3",
            "bg.jpg",
            "normal-hitclap.wav"
        ]
    );
    assert!(zip.by_name("video.mp4").is_err());
    assert!(
        app.paths
            .beatmaps
            .join(format!("bundles/{md5}.osz"))
            .is_file()
    );

    let request = Request::get(&path)
        .header(header::RANGE, "bytes=0-3")
        .body(Body::empty())
        .unwrap();
    let partial = router.clone().oneshot(request).await.unwrap();
    assert_eq!(partial.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        partial.headers()[header::CONTENT_RANGE],
        format!("bytes 0-3/{}", bundle.len())
    );
    assert_eq!(
        partial.headers()[header::CACHE_CONTROL],
        "public, max-age=86400, immutable"
    );
    assert_eq!(&bytes(partial).await[..], b"PK\x03\x04");

    // Served from the cached bundle even once the source archive is gone.
    std::fs::remove_file(app.paths.beatmaps.join("4242.osz")).unwrap();
    assert_eq!(bytes(get(&router, &path).await).await, bundle);
    assert_eq!(
        get(&router, "/media/abcd1234.osz").await.status(),
        StatusCode::NOT_FOUND
    );
}

/// A render through the API with a known (cached-set) mirror map: its JSON
/// carries the player inputs, and its bundle is 404 until the map is cached.
#[tokio::test]
async fn render_json_has_player_inputs() {
    let dir = TempDir::new().unwrap();
    let (app, router) = app(&dir);
    let replay = osr::parse(REPLAY).unwrap();
    app.store
        .remember_set(&replay.beatmap_md5, 757410, Some(5.0))
        .unwrap();
    let skin = osz(&[("skin.ini", b"[General]\nName: Player skin\n")]);
    let skin = json(post(&router, "/api/skins", &[("skin", Some("p.osk"), &skin)]).await).await;
    let skin_id = skin["id"].as_str().unwrap();
    let response = post(
        &router,
        "/api/renders",
        &[
            ("replay", Some("test.osr"), REPLAY),
            ("skin_id", None, skin_id.as_bytes()),
            (
                "options",
                None,
                br#"{"render":{"width":640,"height":360,"fps":60},"music_volume":0.25}"#,
            ),
        ],
    )
    .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let id = json(response).await["id"].as_str().unwrap().to_owned();
    let render = json(get(&router, &format!("/api/renders/{id}")).await).await;
    // Existing fields are unchanged.
    assert_eq!(render["replay_url"], format!("/media/{id}.osr"));
    assert_eq!(render["skin"]["id"], skin_id);
    let player = &render["player"];
    assert_eq!(player["replay_url"], format!("/media/{id}.osr"));
    assert_eq!(player["beatmap_bundle_url"], format!("/media/{id}.osz"));
    assert_eq!(player["beatmap_md5"], replay.beatmap_md5);
    assert_eq!(player["beatmapset_id"], 757410);
    assert_eq!(player["skin_id"], skin_id);
    assert_eq!(player["skin_url"], format!("/api/skins/{skin_id}.osk"));
    assert_eq!(player["options"]["render"]["width"], 640);
    assert_eq!(player["options"]["music_volume"], 0.25);
    // Every RenderOptions field, defaults included, as the renderer got them.
    let defaults = serde_json::to_value(RenderOptions::default()).unwrap();
    for key in defaults.as_object().unwrap().keys() {
        assert!(player["options"].get(key).is_some(), "options.{key}");
    }
    let bundle = get(&router, player["beatmap_bundle_url"].as_str().unwrap()).await;
    assert_eq!(bundle.status(), StatusCode::NOT_FOUND);
    assert_eq!(json(bundle).await["error"], "beatmap_not_ready");
    assert!(app.store.is_active(&id));
}

#[tokio::test]
async fn skin_archives_are_served() {
    let dir = TempDir::new().unwrap();
    let app = app_with_catalog(
        &dir,
        json!([catalog_entry(
            "catalog-skin",
            "https://example.test/skin.osk",
            1,
            b"x"
        )]),
    );
    let router = routes::router(app.clone());
    let archive = osz(&[("skin.ini", b"[General]\nName: Served skin\n")]);
    let skin = json(post(&router, "/api/skins", &[("skin", Some("s.osk"), &archive)]).await).await;
    let path = format!("/api/skins/{}.osk", skin["id"].as_str().unwrap());

    let response = get(&router, &path).await;
    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers();
    assert_eq!(
        headers[header::CONTENT_TYPE],
        "application/x-osu-skin-archive"
    );
    assert_eq!(
        headers[header::CACHE_CONTROL],
        "public, max-age=86400, immutable"
    );
    assert_eq!(headers[header::ACCEPT_RANGES], "bytes");
    assert_eq!(bytes(response).await, archive);

    let request = Request::get(&path)
        .header(header::RANGE, "bytes=0-1")
        .body(Body::empty())
        .unwrap();
    let partial = router.clone().oneshot(request).await.unwrap();
    assert_eq!(partial.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(&bytes(partial).await[..], b"PK");

    for (path, error) in [
        ("/api/skins/default.osk", "builtin_skin"),
        ("/api/skins/catalog-skin.osk", "skin_not_ready"),
        ("/api/skins/abcd1234.osk", "not_found"),
        ("/api/skins/..%2Fsecret.osk", "not_found"),
        ("/api/skins/catalog-skin", "not_found"),
    ] {
        let response = get(&router, path).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
        assert_eq!(json(response).await["error"], error, "{path}");
    }
    // A downloaded catalog skin is served too.
    let catalog = app.paths.skins.join("catalog-skin/skin.osk");
    std::fs::create_dir_all(catalog.parent().unwrap()).unwrap();
    std::fs::write(&catalog, b"x").unwrap();
    // (`ensure` checks the cached file's SHA-256: no download.)
    let entry = app.catalog.entry("catalog-skin").unwrap();
    app.catalog.ensure(entry).await.unwrap();
    let response = get(&router, "/api/skins/catalog-skin.osk").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(&bytes(response).await[..], b"x");
}

/// The instant player's build lives under `$OSU_REPLAY_WEB_DIR/player/`,
/// served at `/static/player/`: wasm with its MIME type, precompressed
/// siblings when the client accepts them.
#[tokio::test]
async fn player_files_are_served_statically() {
    let dir = TempDir::new().unwrap();
    let (app, router) = app(&dir);
    let player = app.web.join("player");
    std::fs::create_dir(&player).unwrap();
    std::fs::write(player.join("osu_player_bg.wasm"), b"\0asm wasm").unwrap();
    std::fs::write(player.join("osu_player_bg.wasm.br"), b"brotli").unwrap();
    std::fs::write(player.join("osu_player.js"), b"export default 1;").unwrap();

    let wasm = get(&router, "/static/player/osu_player_bg.wasm").await;
    assert_eq!(wasm.status(), StatusCode::OK);
    assert_eq!(wasm.headers()[header::CONTENT_TYPE], "application/wasm");
    assert_eq!(bytes(wasm).await, &b"\0asm wasm"[..]);
    let request = Request::get("/static/player/osu_player_bg.wasm")
        .header(header::ACCEPT_ENCODING, "br, gzip")
        .body(Body::empty())
        .unwrap();
    let compressed = router.clone().oneshot(request).await.unwrap();
    assert_eq!(
        compressed.headers()[header::CONTENT_TYPE],
        "application/wasm"
    );
    assert_eq!(compressed.headers()[header::CONTENT_ENCODING], "br");
    assert_eq!(bytes(compressed).await, &b"brotli"[..]);
    let js = get(&router, "/static/player/osu_player.js").await;
    assert!(
        js.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .contains("javascript")
    );
}
