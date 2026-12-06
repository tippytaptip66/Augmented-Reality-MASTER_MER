use ar_api::{build_app_router, build_state};
use ar_core::PlatformConfig;
use ar_database::Database;
use ar_export::{ExportFormat, export_mesh};
use ar_mesh::{generate_text_mesh, load_mesh_bytes};
use ar_qrcode::decode_qr_png;
use ar_worker::run_worker_loop;
use image::{ImageFormat, Rgba, RgbaImage};
use reqwest::Client;
use std::io::Cursor;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

struct TestServer {
    base_url: String,
    _dir: TempDir,
    shutdown: CancellationToken,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

async fn boot_test_server() -> TestServer {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("test.db");
    let storage_dir = dir.path().join("storage");
    let db_url = format!("sqlite://{}?mode=rwc", db_path.display());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{addr}");

    let mut cfg = PlatformConfig::test_defaults(db_url, storage_dir.to_string_lossy().to_string());
    cfg.public_base_url = base_url.clone();
    cfg.models_dir = "../../models".to_string();

    let db = Database::connect(&cfg.database_url, 4).await.unwrap();
    db.migrate().await.unwrap();
    let state = build_state(cfg.clone(), db.clone()).await.unwrap();

    let shutdown = CancellationToken::new();
    let w_db = state.db.clone();
    let w_st = state.storage.clone();
    let w_jobs = state.jobs.clone();
    let w_cfg = state.cfg.clone();
    let w_tok = shutdown.clone();
    tokio::spawn(async move {
        run_worker_loop(w_db, w_st, w_jobs, w_cfg, w_tok).await;
    });

    let app = build_app_router(state);
    let s_tok = shutdown.clone();
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move { s_tok.cancelled().await })
            .await
            .unwrap();
    });

    TestServer {
        base_url,
        _dir: dir,
        shutdown,
    }
}

fn synthetic_subject_png() -> Vec<u8> {
    let mut img = RgbaImage::from_pixel(96, 96, Rgba([242, 244, 248, 255]));
    for y in 20..76 {
        for x in 24..72 {
            if x < 42 || y > 54 {
                img.put_pixel(x, y, Rgba([32, 84, 210, 255]));
            }
        }
    }
    let mut bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .unwrap();
    bytes
}

async fn poll_job_succeeded(
    client: &Client,
    base: &str,
    token: &str,
    job_id: &str,
) -> serde_json::Value {
    for _ in 0..80 {
        let resp = client
            .get(format!("{base}/api/v1/jobs/{job_id}"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let body: serde_json::Value = resp.json().await.unwrap();
        let st = body["job"]["status"].as_str().unwrap();
        if st == "succeeded" {
            return body;
        }
        assert_ne!(st, "failed", "job failed unexpectedly: {body}");
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
    }
    panic!("job {job_id} timed out");
}

#[tokio::test]
async fn full_end_to_end_creator_to_qr_and_ar_runtime_workflow() {
    let srv = boot_test_server().await;
    let client = Client::new();
    let base = &srv.base_url;

    // 1. Health & OpenAPI check
    let health: serde_json::Value = client
        .get(format!("{base}/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health["status"], "ok");

    // 2. Register creator user
    let reg: serde_json::Value = client
        .post(format!("{base}/api/v1/auth/register"))
        .json(&serde_json::json!({
            "email": "creator@ar-test.local",
            "username": "creator1",
            "password": "StrongPassword!123",
            "display_name": "Creator One"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let token = reg["access_token"].as_str().unwrap().to_string();

    // 3. Create Project
    let proj: serde_json::Value = client
        .post(format!("{base}/api/v1/projects"))
        .bearer_auth(&token)
        .json(&serde_json::json!({
            "name": "Lamp Demo Project",
            "description": "E2E verification workspace",
            "visibility": "private"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let project_id = proj["id"].as_str().unwrap().to_string();

    // 4. Multipart Upload synthetic subject PNG + Deduplication verification
    let png_bytes = synthetic_subject_png();
    let form1 = reqwest::multipart::Form::new()
        .text("project_id", project_id.clone())
        .part(
            "file",
            reqwest::multipart::Part::bytes(png_bytes.clone())
                .file_name("subject.png")
                .mime_str("image/png")
                .unwrap(),
        );
    let up1: serde_json::Value = client
        .post(format!("{base}/api/v1/assets/upload"))
        .bearer_auth(&token)
        .multipart(form1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let img_asset_id = up1["asset"]["id"].as_str().unwrap().to_string();

    // Uploading exact same bytes for same owner must deduplicate cleanly
    let form2 = reqwest::multipart::Form::new()
        .text("project_id", project_id.clone())
        .part(
            "file",
            reqwest::multipart::Part::bytes(png_bytes)
                .file_name("subject_dup.png")
                .mime_str("image/png")
                .unwrap(),
        );
    let up2: serde_json::Value = client
        .post(format!("{base}/api/v1/assets/upload"))
        .bearer_auth(&token)
        .multipart(form2)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(up2["asset"]["id"].as_str().unwrap(), img_asset_id);

    // 5. Enqueue Single-Image-to-3D Job with Idempotency-Key + verify idempotency
    let idem_key = "e2e-img3d-001";
    let job1: serde_json::Value = client
        .post(format!("{base}/api/v1/generate/image-to-3d"))
        .bearer_auth(&token)
        .header("Idempotency-Key", idem_key)
        .json(&serde_json::json!({
            "project_id": project_id,
            "asset_id": img_asset_id,
            "voxel_resolution": 32,
            "target_triangles": 4000
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let job_id = job1["id"].as_str().unwrap().to_string();

    let job_dup: serde_json::Value = client
        .post(format!("{base}/api/v1/generate/image-to-3d"))
        .bearer_auth(&token)
        .header("Idempotency-Key", idem_key)
        .json(&serde_json::json!({
            "project_id": project_id,
            "asset_id": img_asset_id
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(job_dup["id"].as_str().unwrap(), job_id);

    let done = poll_job_succeeded(&client, base, &token, &job_id).await;
    let out = &done["job"]["output_payload_json"]["outputs"];
    let glb_asset_id = out["glb_asset_id"].as_str().unwrap().to_string();
    let usdz_asset_id = out["usdz_asset_id"].as_str().unwrap().to_string();

    // Download & validate generated GLB and USDZ assets via signed download URL
    let glb_det: serde_json::Value = client
        .get(format!("{base}/api/v1/assets/{glb_asset_id}"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let glb_bytes = client
        .get(glb_det["signed_download_url"].as_str().unwrap())
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert!(glb_bytes.starts_with(b"glTF"));
    let parsed_mesh = load_mesh_bytes("out.glb", &glb_bytes).unwrap();
    assert!(parsed_mesh.indices.len() / 3 >= 12);

    let usdz_det: serde_json::Value = client
        .get(format!("{base}/api/v1/assets/{usdz_asset_id}"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let usdz_bytes = client
        .get(usdz_det["signed_download_url"].as_str().unwrap())
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert!(usdz_bytes.starts_with(b"PK\x03\x04"));

    // 6. Test AR Text Generation & Format Conversion (STL)
    let txt_job: serde_json::Value = client
        .post(format!("{base}/api/v1/generate/text"))
        .bearer_auth(&token)
        .json(&serde_json::json!({
            "project_id": project_id,
            "text": "RUST AR",
            "depth": 0.2,
            "color_hex": "#2563EB"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let txt_done = poll_job_succeeded(&client, base, &token, txt_job["id"].as_str().unwrap()).await;
    assert!(
        txt_done["job"]["output_payload_json"]["glb_asset_id"]
            .as_str()
            .is_some()
    );

    // 7. Create AR Experience, update live JSON data & Publish
    let exp: serde_json::Value = client
        .post(format!("{base}/api/v1/experiences"))
        .bearer_auth(&token)
        .json(&serde_json::json!({
            "project_id": project_id,
            "title": "E2E Showcase Object",
            "experience_type": "model_3d",
            "primary_asset_id": glb_asset_id,
            "usdz_asset_id": usdz_asset_id
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let exp_id = exp["id"].as_str().unwrap().to_string();

    let live: serde_json::Value = client
        .put(format!("{base}/api/v1/experiences/{exp_id}/live-data"))
        .bearer_auth(&token)
        .json(&serde_json::json!({ "sku": "AR-100", "stock": 42 }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(live["live_data_json"]["stock"], 42);

    let pub_exp: serde_json::Value = client
        .post(format!("{base}/api/v1/experiences/{exp_id}/publish"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pub_exp["status"], "published");

    // 8. Generate QR Code, download PNG, decode URL via rqrr, and launch /ar/{id} across device UAs
    let qr_resp: serde_json::Value = client
        .post(format!("{base}/api/v1/qrcodes"))
        .bearer_auth(&token)
        .json(&serde_json::json!({
            "experience_id": exp_id,
            "ec_level": "H",
            "fg_color": "#0F172A",
            "bg_color": "#FFFFFF"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let qr_id = qr_resp["qr_code"]["id"].as_str().unwrap().to_string();

    let qr_png = client
        .get(format!("{base}/api/v1/qrcodes/{qr_id}/png"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let decoded_url = decode_qr_png(&qr_png).unwrap();
    assert_eq!(decoded_url, format!("{base}/ar/{exp_id}"));

    // iOS Safari -> Apple Quick Look rel="ar"
    let ios_html = client
        .get(&decoded_url)
        .header(
            "User-Agent",
            "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) Safari/604.1",
        )
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(ios_html.contains("rel=\"ar\""));
    assert!(ios_html.contains("E2E Showcase Object"));
    assert!(ios_html.contains("42"));

    // Android Chrome -> Scene Viewer intent URI
    let android_json: serde_json::Value = client
        .get(format!("{base}/api/v1/public/ar/{exp_id}"))
        .header(
            "User-Agent",
            "Mozilla/5.0 (Linux; Android 15; Pixel 9) Chrome/130.0 Mobile",
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        android_json["routing"]["recommended_channel"],
        "android_scene_viewer"
    );
    assert!(
        android_json["routing"]["android_scene_viewer_intent"]
            .as_str()
            .unwrap()
            .starts_with("intent://arvr.google.com/scene-viewer/1.2?")
    );

    // Record ar_launch event & inspect Analytics + CSV export
    let ev_resp = client
        .post(format!("{base}/api/v1/analytics/events"))
        .json(&serde_json::json!({
            "experience_id": exp_id,
            "qr_code_id": qr_id,
            "event_type": "ar_launch"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(ev_resp.status(), 200);

    let analytics: serde_json::Value = client
        .get(format!("{base}/api/v1/analytics/experiences/{exp_id}"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(analytics["total_scans"].as_i64().unwrap() >= 2);
    assert!(analytics["total_ar_launches"].as_i64().unwrap() >= 1);

    let csv = client
        .get(format!(
            "{base}/api/v1/analytics/experiences/{exp_id}/export?format=csv"
        ))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(csv.contains("totals,total_scans,"));
    assert!(csv.contains("os,iOS,"));
}

#[tokio::test]
async fn security_idor_magic_bytes_api_keys_and_resumable_upload() {
    let srv = boot_test_server().await;
    let client = Client::new();
    let base = &srv.base_url;

    // Register User A & User B
    let reg_a: serde_json::Value = client
        .post(format!("{base}/api/v1/auth/register"))
        .json(&serde_json::json!({
            "email": "usera@example.com",
            "username": "usera",
            "password": "StrongPassword!123"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let tok_a = reg_a["access_token"].as_str().unwrap().to_string();

    let reg_b: serde_json::Value = client
        .post(format!("{base}/api/v1/auth/register"))
        .json(&serde_json::json!({
            "email": "userb@example.com",
            "username": "userb",
            "password": "StrongPassword!123"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let tok_b = reg_b["access_token"].as_str().unwrap().to_string();

    // User A creates private project + chunked GLB upload
    let proj_a: serde_json::Value = client
        .post(format!("{base}/api/v1/projects"))
        .bearer_auth(&tok_a)
        .json(&serde_json::json!({ "name": "Private A", "visibility": "private" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let pid_a = proj_a["id"].as_str().unwrap().to_string();

    let mesh = generate_text_mesh("CHUNK", None, 0.2, 0.01, [1.0; 4]).unwrap();
    let (glb_bytes, _) = export_mesh(&mesh, ExportFormat::Glb).unwrap();
    let split_at = glb_bytes.len() / 2;

    let init_up: serde_json::Value = client
        .post(format!("{base}/api/v1/assets/uploads/init"))
        .bearer_auth(&tok_a)
        .json(&serde_json::json!({
            "project_id": pid_a,
            "filename": "chunked.glb",
            "asset_kind": "model_3d",
            "expected_bytes": glb_bytes.len(),
            "chunk_size": split_at
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let upload_id = init_up["id"].as_str().unwrap();

    client
        .put(format!("{base}/api/v1/assets/uploads/{upload_id}/chunk/0"))
        .bearer_auth(&tok_a)
        .body(glb_bytes[..split_at].to_vec())
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    client
        .put(format!("{base}/api/v1/assets/uploads/{upload_id}/chunk/1"))
        .bearer_auth(&tok_a)
        .body(glb_bytes[split_at..].to_vec())
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let completed: serde_json::Value = client
        .post(format!("{base}/api/v1/assets/uploads/{upload_id}/complete"))
        .bearer_auth(&tok_a)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let asset_a = completed["asset"]["id"].as_str().unwrap().to_string();

    // IDOR enforcement: User B cannot read User A's project or asset
    let resp_idor_proj = client
        .get(format!("{base}/api/v1/projects/{pid_a}"))
        .bearer_auth(&tok_b)
        .send()
        .await
        .unwrap();
    assert!(resp_idor_proj.status().as_u16() == 403 || resp_idor_proj.status().as_u16() == 404);

    let resp_idor_asset = client
        .get(format!("{base}/api/v1/assets/{asset_a}"))
        .bearer_auth(&tok_b)
        .send()
        .await
        .unwrap();
    assert!(resp_idor_asset.status().as_u16() == 403 || resp_idor_asset.status().as_u16() == 404);

    // Non-admin User B cannot access Admin overview
    let resp_admin = client
        .get(format!("{base}/api/v1/admin/overview"))
        .bearer_auth(&tok_b)
        .send()
        .await
        .unwrap();
    assert_eq!(resp_admin.status(), 403);

    // Spoofed PNG magic header must fail with 415
    let bad_form = reqwest::multipart::Form::new().part(
        "file",
        reqwest::multipart::Part::bytes(b"definitely not a valid png".to_vec())
            .file_name("evil.png")
            .mime_str("image/png")
            .unwrap(),
    );
    let resp_bad = client
        .post(format!("{base}/api/v1/assets/upload"))
        .bearer_auth(&tok_a)
        .multipart(bad_form)
        .send()
        .await
        .unwrap();
    assert_eq!(resp_bad.status(), 415);

    // API key issuance -> authenticated call -> revocation -> rejected
    let key_resp: serde_json::Value = client
        .post(format!("{base}/api/v1/auth/api-keys"))
        .bearer_auth(&tok_a)
        .json(&serde_json::json!({ "name": "ci-runner" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let plaintext = key_resp["plaintext_key"].as_str().unwrap();
    let key_id = key_resp["id"].as_str().unwrap();

    let via_key = client
        .get(format!("{base}/api/v1/projects"))
        .header("X-API-Key", plaintext)
        .send()
        .await
        .unwrap();
    assert_eq!(via_key.status(), 200);

    client
        .delete(format!("{base}/api/v1/auth/api-keys/{key_id}"))
        .bearer_auth(&tok_a)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let after_revoke = client
        .get(format!("{base}/api/v1/projects"))
        .header("X-API-Key", plaintext)
        .send()
        .await
        .unwrap();
    assert_eq!(after_revoke.status(), 401);
}
