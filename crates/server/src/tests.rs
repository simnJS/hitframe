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
use serde_json::Value;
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
        credentials: None,
        fake_render: true,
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
    assert_eq!(json(second).await, first);
    let library = json(get(&router, "/api/skins").await).await;
    assert_eq!(library["skins"].as_array().unwrap().len(), 2);
    assert_eq!(library["skins"][0]["id"], "default");
    assert_eq!(library["skins"][1], first);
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
    let (mut first, _) = store.next().unwrap().unwrap();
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
        assert_eq!(store.next().unwrap().unwrap().0.id, id);
    }
    assert!(store.next().unwrap().is_none());
}
